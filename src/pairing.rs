//! Local pairing admission. Each endpoint verifies its peer independently.
//!
//! - [`Pairing`] preserves the original API with a 60-second window, one candidate
//!   and full fingerprint approval via `approve(prompt, verified)`. See
//!   `identity.rs`, `transport.rs` and `desktop/src/peer.rs`.
//! - [`PairingWindow`] (responder, D-08) wraps that slot and limits attempts to
//!   three per window, charged on a valid `Commit` before releasing `Nonce`.
//!   It handles up to eight simultaneous `pair/1` sessions, a two-second
//!   `Reveal` deadline and UI closure reasons. Only an explicit local call to
//!   [`PairingWindow::open`] opens the window.
//! - [`OutboundPairing`] (initiator, `PairWith`) belongs to a single connection
//!   and leaves all responder windows untouched.
//!
//! The caller provides time and nonces. The state machine performs no I/O.

use crate::pair_sas::{
    Abort, Confirmation, NonceSource, PairAbortReason, PairMsg, SasCode, SasInitiator, SasPhase,
    SasResponder, SasSession,
};
use ring::digest::{digest, SHA256};
use rustls::pki_types::CertificateDer;
use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Apply this limit before reading a certificate from a stream as well.
pub const MAX_CERTIFICATE_BYTES: usize = 16 * 1024;
pub const PAIRING_WINDOW: Duration = Duration::from_secs(60);

/// Display this full certificate fingerprint on the device that owns the key.
pub fn fingerprint(cert: &CertificateDer<'_>) -> [u8; 32] {
    digest(&SHA256, cert.as_ref()).as_ref().try_into().unwrap()
}

/// Local approval prompt, bound to exactly one offer on one endpoint.
#[derive(Debug)]
pub struct Prompt {
    attempt: Arc<()>,
    pub fingerprint: [u8; 32],
}

#[derive(Default)]
pub struct Pairing {
    deadline: Option<Instant>,
    pending: Option<(Arc<()>, CertificateDer<'static>)>,
}

impl Pairing {
    /// Open a fresh window in response to a local user action.
    pub fn open(&mut self, now: Instant) {
        self.cancel();
        self.deadline = now.checked_add(PAIRING_WINDOW);
    }

    /// Close the entire local pairing window and discard its pending request.
    pub fn cancel(&mut self) {
        self.deadline = None;
        self.pending = None;
    }

    fn is_open(&mut self, now: Instant) -> bool {
        if self.deadline.is_some_and(|end| now < end) {
            return true;
        }
        self.cancel();
        false
    }

    /// Accept one candidate per locally opened window. Supply the local monotonic time.
    pub fn offer(&mut self, cert: CertificateDer<'static>, now: Instant) -> Option<Prompt> {
        if !self.is_open(now) || self.pending.is_some() {
            return None;
        }
        if !check_cert_size(&cert) {
            self.cancel();
            return None;
        }
        let attempt = Arc::new(());
        let prompt = Prompt {
            attempt: Arc::clone(&attempt),
            fingerprint: fingerprint(&cert),
        };
        // An incoming Vec can have excess capacity even when its length is small.
        self.pending = Some((attempt, cert.as_ref().to_vec().into()));
        Some(prompt)
    }

    fn take_candidate(&mut self, prompt: &Prompt, now: Instant) -> Option<CertificateDer<'static>> {
        if !self.is_open(now) || !Arc::ptr_eq(&self.pending.as_ref()?.0, &prompt.attempt) {
            return None;
        }
        let (_, cert) = self.pending.take()?;
        self.cancel();
        Some(cert)
    }

    /// Deny the request associated with this prompt while it is still active.
    pub fn deny(&mut self, prompt: &Prompt, now: Instant) -> bool {
        self.take_candidate(prompt, now).is_some()
    }

    /// Supply the full fingerprint obtained independently from the other device.
    /// Use the returned exact DER pin in mutual TLS. Persist trust only after
    /// the handshake proves possession of both private keys. A replacement
    /// certificate requires fresh pairing, even if the public key is reused.
    pub fn approve(
        &mut self,
        prompt: &Prompt,
        verified: &[u8; 32],
        now: Instant,
    ) -> Option<CertificateDer<'static>> {
        let cert = self.take_candidate(prompt, now)?;
        (fingerprint(&cert) == *verified).then_some(cert)
    }
}

/// Maximum attempts per window.
pub const MAX_ATTEMPTS: u8 = 3;
/// Concurrent inbound `pair/1` sessions per window. Excess sessions abort with Busy.
pub const MAX_INBOUND_SESSIONS: usize = 8;

/// Inbound session ID. Each `PairingWindow` allocates increasing IDs without reuse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InboundId(pub u64);

/// Reason the window closed, for the UI (F-8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    Expired,
    Paired,
    Rejected,
    AttemptsExhausted,
    Cancelled,
    /// The window closed as `Paired` but the session produced no result. The peer disconnected
    /// before sending `Confirm` or aborted for a reason other than rejection.
    Failed,
}

impl CloseReason {
    pub fn code(self) -> &'static str {
        match self {
            CloseReason::Expired => "expired",
            CloseReason::Paired => "paired",
            CloseReason::Rejected => "rejected",
            CloseReason::AttemptsExhausted => "attempts_exhausted",
            CloseReason::Cancelled => "cancelled",
            CloseReason::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowState {
    /// `None` until the window first opens.
    Closed(Option<CloseReason>),
    Open {
        until: Instant,
        attempts_left: u8,
    },
}

/// Candidate awaiting the local user's decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateView {
    pub name: String,
    pub code: SasCode,
    pub fingerprint: [u8; 32],
    /// `true` on the initiating side ([`OutboundPairing`]).
    pub initiator: bool,
}

/// Pairing outcome. Store the exact DER bytes of `peer_cert` in the trust entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paired {
    pub peer_cert: CertificateDer<'static>,
    pub fingerprint: [u8; 32],
    pub name: String,
    /// `true` if the connection dropped before both peer `Confirm` and `ConfirmAck` arrived.
    pub pending: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// Messages to send to the peer in order.
    pub send: Vec<PairMsg>,
    /// Set on the step that makes the code available.
    pub prompt: Option<CandidateView>,
    pub paired: Option<Paired>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// A candidate awaits a local decision. Keep the existing window.
    CandidateWaiting,
}

fn proto_abort() -> Abort {
    Abort::local(PairAbortReason::Protocol)
}

fn check_cert_size(cert: &CertificateDer<'_>) -> bool {
    !cert.is_empty() && cert.len() <= MAX_CERTIFICATE_BYTES
}

struct Session {
    sas: SasResponder,
    cert: CertificateDer<'static>,
    fp: [u8; 32],
    prompt: Option<Prompt>,
    local_confirmed: bool,
    reported: bool,
}

impl Session {
    /// Sending `Nonce` consumed one attempt.
    fn charged(&self) -> bool {
        self.sas.phase() != SasPhase::AwaitCommit
    }

    fn view(&self) -> Option<CandidateView> {
        Some(CandidateView {
            name: self.sas.peer_name().unwrap_or_default().to_owned(),
            code: self.sas.code()?,
            fingerprint: self.fp,
            initiator: false,
        })
    }

    fn paired(&self, pending: bool) -> Paired {
        Paired {
            peer_cert: self.cert.clone(),
            fingerprint: self.fp,
            name: self.sas.peer_name().unwrap_or_default().to_owned(),
            pending,
        }
    }

    fn take_complete(&mut self) -> Option<Paired> {
        if self.reported || self.sas.confirmation() != Confirmation::Complete {
            return None;
        }
        self.reported = true;
        Some(self.paired(false))
    }
}

/// Responder's pairing window. Only explicit user action opens it. `state`, `poll`, `step`,
/// `accept` and `disconnected` can only close it.
pub struct PairingWindow {
    fp_self: [u8; 32],
    name: String,
    /// Each slot starts with deadline `until`. Only an active dialog can have its own deadline,
    /// which never extends admission for new sessions.
    slot: Pairing,
    state: WindowState,
    opened_at: Option<Instant>,
    sessions: BTreeMap<InboundId, Session>,
    next_id: u64,
    candidate: Option<InboundId>,
    /// Track the session that closed the window as `Paired` so failure can update the label.
    paired_by: Option<InboundId>,
    /// Aborts waiting for `poll`.
    queue: Vec<(InboundId, Abort)>,
}

impl PairingWindow {
    pub fn new(fp_self: [u8; 32], mut name: String) -> Self {
        name.truncate(name.floor_char_boundary(crate::proto::MAX_NAME_BYTES));
        PairingWindow {
            fp_self,
            name,
            slot: Pairing::default(),
            state: WindowState::Closed(None),
            opened_at: None,
            sessions: BTreeMap::new(),
            next_id: 0,
            candidate: None,
            paired_by: None,
            queue: Vec::new(),
        }
    }

    /// Explicit local action opens a 60-second window with three attempts. Old sessions without
    /// local confirmation receive Busy through `poll`.
    pub fn open(&mut self, now: Instant) -> Result<(), OpenError> {
        self.expire(now);
        if self.candidate.is_some() {
            return Err(OpenError::CandidateWaiting);
        }
        let victims: Vec<InboundId> = self
            .sessions
            .iter()
            .filter(|(_, s)| !s.local_confirmed)
            .map(|(id, _)| *id)
            .collect();
        for id in victims {
            self.terminate(id, Abort::local(PairAbortReason::Busy));
        }
        self.slot.open(now);
        self.opened_at = Some(now);
        self.paired_by = None;
        self.state = WindowState::Open {
            until: now.checked_add(PAIRING_WINDOW).unwrap_or(now),
            attempts_left: MAX_ATTEMPTS,
        };
        Ok(())
    }

    /// User closure sets `Cancelled` and aborts sessions without local confirmation with Busy.
    pub fn close(&mut self, now: Instant) {
        self.expire(now);
        if self.candidate.is_some() || matches!(self.state, WindowState::Open { .. }) {
            self.close_window(CloseReason::Cancelled);
        }
    }

    pub fn state(&mut self, now: Instant) -> WindowState {
        self.expire(now);
        self.check_exhausted();
        self.state
    }

    /// Register an incoming `pair/1` session after TLS and before any messages. This costs no
    /// attempts.
    pub fn accept(
        &mut self,
        peer_cert: CertificateDer<'static>,
        exporter: [u8; 32],
        now: Instant,
        rng: &mut dyn NonceSource,
    ) -> Result<InboundId, Abort> {
        if !check_cert_size(&peer_cert) {
            return Err(proto_abort());
        }
        let fp = fingerprint(&peer_cert);
        if fp == self.fp_self {
            return Err(proto_abort());
        }
        self.expire(now);
        let open_with_quota = matches!(
            self.state,
            WindowState::Open {
                attempts_left: 1..,
                ..
            }
        );
        if !open_with_quota
            || self.candidate.is_some()
            || self.sessions.len() + self.queue.len() >= MAX_INBOUND_SESSIONS
        {
            return Err(Abort::local(PairAbortReason::Busy));
        }
        let sas = SasResponder::new(exporter, self.fp_self, fp, self.name.clone(), rng)
            .map_err(|_| proto_abort())?;
        // Copy the exact DER bytes without spare capacity.
        let cert: CertificateDer<'static> = peer_cert.as_ref().to_vec().into();
        let id = InboundId(self.next_id);
        self.next_id += 1;
        self.sessions.insert(
            id,
            Session {
                sas,
                cert,
                fp,
                prompt: None,
                local_confirmed: false,
                reported: false,
            },
        );
        Ok(id)
    }

    pub fn step(&mut self, id: InboundId, msg: PairMsg, now: Instant) -> Result<Progress, Abort> {
        self.begin(id, now)?;
        // Only the first valid `Commit` consumes an attempt in this call.
        let awaiting_commit = self.sessions[&id].sas.phase() == SasPhase::AwaitCommit;
        if awaiting_commit {
            let allowed = matches!(
                self.state,
                WindowState::Open {
                    attempts_left: 1..,
                    ..
                }
            ) && self.candidate.is_none();
            if !allowed {
                self.end_session(id, None);
                return Err(Abort::local(PairAbortReason::Busy));
            }
        }
        let s = self.sessions.get_mut(&id).expect("checked by begin");
        let had_code = s.sas.code().is_some();
        let send = match s.sas.step(msg, now) {
            Ok(send) => send,
            Err(abort) => {
                self.end_session(id, Some(&abort));
                return Err(abort);
            }
        };
        if awaiting_commit && s.sas.phase() != SasPhase::AwaitCommit {
            if let WindowState::Open { attempts_left, .. } = &mut self.state {
                *attempts_left = attempts_left.saturating_sub(1);
            }
        }
        let mut progress = Progress {
            send,
            ..Progress::default()
        };
        if !had_code && s.sas.code().is_some() {
            if self.candidate.is_some() {
                self.end_session(id, None);
                return Err(Abort::local(PairAbortReason::Busy));
            }
            match self.slot.offer(s.cert.clone(), now) {
                Some(prompt) => {
                    s.prompt = Some(prompt);
                    self.candidate = Some(id);
                    progress.prompt = s.view();
                }
                None => {
                    self.end_session(id, None);
                    self.expire(now);
                    return Err(Abort::local(PairAbortReason::Timeout));
                }
            }
        }
        let s = self.sessions.get_mut(&id).expect("still present");
        progress.paired = s.take_complete();
        Ok(progress)
    }

    /// `pair/2` allows time to compare codes and then review the request. Only the active
    /// candidate receives the new deadline. Without this call, `pair/1` keeps the window deadline.
    pub(crate) fn set_candidate_deadline(
        &mut self,
        id: InboundId,
        now: Instant,
        deadline: Instant,
    ) -> bool {
        self.expire(now);
        if self.candidate != Some(id) || deadline <= now {
            return false;
        }
        self.slot.deadline = Some(deadline);
        true
    }

    pub fn decide(&mut self, id: InboundId, accept: bool, now: Instant) -> Result<Progress, Abort> {
        self.begin(id, now)?;
        if self.sessions.get(&id).is_some_and(|s| s.local_confirmed) {
            // Reject a repeated decision after confirmation while preserving the session so a
            // later disconnect can still produce `Paired { pending }`.
            return Err(proto_abort());
        }
        if self.candidate != Some(id) {
            self.end_session(id, None);
            return Err(proto_abort());
        }
        let s = self.sessions.get_mut(&id).expect("checked by begin");
        let Some(prompt) = s.prompt.take() else {
            self.end_session(id, None);
            return Err(proto_abort());
        };
        if !accept {
            let _ = self.slot.deny(&prompt, now);
            let mut s = self.sessions.remove(&id).expect("present");
            self.candidate = None;
            let abort = match s.sas.decide(false) {
                Err(abort) => abort,
                Ok(_) => Abort::local(PairAbortReason::UserRejected),
            };
            self.close_window(CloseReason::Rejected);
            return Err(abort);
        }
        let fp = s.fp;
        if self.slot.approve(&prompt, &fp, now).is_none() {
            self.end_session(id, None);
            self.expire(now);
            if matches!(self.state, WindowState::Open { .. }) {
                self.close_window(CloseReason::Expired);
            }
            return Err(Abort::local(PairAbortReason::Timeout));
        }
        // Close as `Paired` before sending Confirm. This session survives closure.
        let s = self.sessions.get_mut(&id).expect("present");
        s.local_confirmed = true;
        self.candidate = None;
        self.close_window(CloseReason::Paired);
        self.paired_by = Some(id);
        let s = self.sessions.get_mut(&id).expect("confirmed session kept");
        match s.sas.decide(true) {
            Ok(send) => Ok(Progress {
                send,
                prompt: None,
                paired: s.take_complete(),
            }),
            Err(abort) => {
                self.end_session(id, Some(&abort));
                Err(abort)
            }
        }
    }

    pub(crate) fn confirming(&self) -> bool {
        self.paired_by
            .is_some_and(|id| self.sessions.contains_key(&id))
    }

    /// A late result for an earlier session must leave a newer window alone.
    pub(crate) fn save_failed(&mut self, id: InboundId) {
        if self.paired_by == Some(id)
            && self.state == WindowState::Closed(Some(CloseReason::Paired))
        {
            self.state = WindowState::Closed(Some(CloseReason::Failed));
        }
    }

    /// Cancel locally after permissions change. Withhold pending trust even if both sides
    /// confirmed. Leave other windows intact.
    pub(crate) fn discard(&mut self, id: InboundId) {
        if self.candidate == Some(id) || self.paired_by == Some(id) {
            self.close_window(CloseReason::Cancelled);
        }
        self.queue.retain(|(q, _)| *q != id);
        self.sessions.remove(&id);
    }

    /// Handle a disconnect. Return `Some` when the pairing result needs saving.
    pub fn disconnected(&mut self, id: InboundId, now: Instant) -> Option<Paired> {
        self.expire(now);
        self.queue.retain(|(q, _)| *q != id);
        let s = self.sessions.remove(&id)?;
        if self.candidate == Some(id) {
            self.candidate = None;
            self.reset_slot();
        }
        self.relabel_if_failed(id, &s, None);
        let paired = match s.sas.confirmation() {
            Confirmation::Pending => Some(s.paired(true)),
            Confirmation::Complete if !s.reported => Some(s.paired(false)),
            _ => None,
        };
        self.check_exhausted();
        paired
    }

    /// Process deadlines and drain queued aborts.
    pub fn poll(&mut self, now: Instant) -> Vec<(InboundId, Abort)> {
        self.expire(now);
        let timed_out: Vec<(InboundId, Abort)> = self
            .sessions
            .iter_mut()
            .filter_map(|(id, s)| s.sas.poll(now).err().map(|a| (*id, a)))
            .collect();
        for (id, abort) in timed_out {
            self.terminate(id, abort);
        }
        self.check_exhausted();
        std::mem::take(&mut self.queue)
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        let window = match self.state {
            WindowState::Open { until, .. } => Some(until),
            WindowState::Closed(_) => None,
        };
        self.sessions
            .values()
            .filter_map(|s| s.sas.deadline())
            .chain(window)
            .chain(self.candidate.and(self.slot.deadline))
            .min()
    }

    pub fn candidate(&self) -> Option<(InboundId, CandidateView)> {
        let id = self.candidate?;
        Some((id, self.sessions.get(&id)?.view()?))
    }

    // ---- internal ----

    /// Before `step` or `decide`, validate the ID and process expiration. Return this session's
    /// abort immediately if it expired.
    fn begin(&mut self, id: InboundId, now: Instant) -> Result<(), Abort> {
        if !self.sessions.contains_key(&id) {
            return Err(proto_abort());
        }
        self.expire(now);
        if !self.sessions.contains_key(&id) {
            if let Some(pos) = self.queue.iter().position(|(q, _)| *q == id) {
                return Err(self.queue.remove(pos).1);
            }
            return Err(proto_abort());
        }
        Ok(())
    }

    fn expire(&mut self, now: Instant) {
        if let WindowState::Open { until, .. } = self.state {
            if now >= until {
                self.close_window(CloseReason::Expired);
            }
        }
        if let Some(id) = self.candidate {
            if !self.slot.is_open(now) {
                self.terminate(id, Abort::local(PairAbortReason::Timeout));
            }
        }
    }

    /// The quota is exhausted and no remaining session has sent `Nonce`.
    fn check_exhausted(&mut self) {
        if let WindowState::Open {
            attempts_left: 0, ..
        } = self.state
        {
            // Locally confirmed sessions from earlier windows cannot keep this one open (m-1).
            if !self
                .sessions
                .values()
                .any(|s| s.charged() && !s.local_confirmed)
            {
                self.close_window(CloseReason::AttemptsExhausted);
            }
        }
    }

    fn reset_slot(&mut self) {
        match (self.state, self.opened_at) {
            (WindowState::Open { .. }, Some(at)) => self.slot.open(at),
            _ => self.slot.cancel(),
        }
    }

    fn close_window(&mut self, reason: CloseReason) {
        self.state = WindowState::Closed(Some(reason));
        // When admission ends, expire() checks each dialog deadline separately. Explicit closure
        // still cancels dialogs immediately.
        if reason != CloseReason::Expired || self.candidate.is_none() {
            self.slot.cancel();
            self.candidate = None;
        }
        let victims: Vec<(InboundId, Abort)> = self
            .sessions
            .iter()
            .filter(|(id, s)| !s.local_confirmed && self.candidate != Some(**id))
            .filter_map(|(id, s)| {
                let why = match reason {
                    // Keep sessions awaiting Commit and reply Busy when Commit arrives.
                    CloseReason::Expired => s.charged().then_some(PairAbortReason::Timeout)?,
                    CloseReason::AttemptsExhausted => return None,
                    _ => PairAbortReason::Busy,
                };
                Some((*id, Abort::local(why)))
            })
            .collect();
        for (id, abort) in victims {
            self.sessions.remove(&id);
            self.queue.push((id, abort));
        }
    }

    /// The session that closed the window as `Paired` produced no result. Show `Rejected` for peer
    /// rejection and `Failed` otherwise. Clear the paired indication.
    fn relabel_if_failed(&mut self, id: InboundId, s: &Session, abort: Option<&Abort>) {
        if self.paired_by != Some(id)
            || self.state != WindowState::Closed(Some(CloseReason::Paired))
            || matches!(
                s.sas.confirmation(),
                Confirmation::Pending | Confirmation::Complete
            )
        {
            return;
        }
        let rejected = abort.is_some_and(|a| a.remote && a.why == PairAbortReason::UserRejected);
        self.state = WindowState::Closed(Some(if rejected {
            CloseReason::Rejected
        } else {
            CloseReason::Failed
        }));
    }

    /// Abort the session and queue the result for `poll`.
    fn terminate(&mut self, id: InboundId, abort: Abort) {
        if self.sessions.contains_key(&id) {
            self.end_session(id, None);
            self.queue.push((id, abort));
        }
    }

    /// Discard a terminal session and free the candidate slot without extending the window.
    fn end_session(&mut self, id: InboundId, abort: Option<&Abort>) {
        let Some(s) = self.sessions.remove(&id) else {
            return;
        };
        self.relabel_if_failed(id, &s, abort);
        if self.candidate == Some(id) {
            self.candidate = None;
            let rejected =
                abort.is_some_and(|a| a.remote && a.why == PairAbortReason::UserRejected);
            if rejected {
                // Rejection by either user closes the window.
                self.close_window(CloseReason::Rejected);
            } else {
                self.reset_slot();
            }
        }
        self.check_exhausted();
    }
}

/// Initiator bound to a single outbound connection.
///
/// The caller enforces handshake and dialog deadlines by closing the connection and calling
/// `disconnected`. This type imposes no timeout on `Nonce`, the user decision or `ConfirmAck`.
pub struct OutboundPairing {
    sas: SasInitiator,
    cert: CertificateDer<'static>,
    fp: [u8; 32],
    reported: bool,
}

impl OutboundPairing {
    /// Return the session and the initial `Commit` to send.
    pub fn new(
        peer_cert: CertificateDer<'static>,
        exporter: [u8; 32],
        fp_self: [u8; 32],
        name: String,
        rng: &mut dyn NonceSource,
    ) -> io::Result<(Self, PairMsg)> {
        if !check_cert_size(&peer_cert) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "peer certificate size out of range",
            ));
        }
        let fp = fingerprint(&peer_cert);
        let (sas, commit) = SasInitiator::new(exporter, fp_self, fp, name, rng)?;
        let cert: CertificateDer<'static> = peer_cert.as_ref().to_vec().into();
        Ok((
            OutboundPairing {
                sas,
                cert,
                fp,
                reported: false,
            },
            commit,
        ))
    }

    pub fn step(&mut self, msg: PairMsg, now: Instant) -> Result<Progress, Abort> {
        let had_code = self.sas.code().is_some();
        let send = self.sas.step(msg, now)?;
        Ok(Progress {
            send,
            prompt: if had_code { None } else { self.candidate() },
            paired: self.take_complete(),
        })
    }

    pub fn decide(&mut self, accept: bool, _now: Instant) -> Result<Progress, Abort> {
        let send = self.sas.decide(accept)?;
        Ok(Progress {
            send,
            prompt: None,
            paired: self.take_complete(),
        })
    }

    pub fn candidate(&self) -> Option<CandidateView> {
        if matches!(self.sas.phase(), SasPhase::Aborted(_)) {
            return None;
        }
        Some(CandidateView {
            name: self.sas.peer_name().unwrap_or_default().to_owned(),
            code: self.sas.code()?,
            fingerprint: self.fp,
            initiator: true,
        })
    }

    pub fn disconnected(&mut self) -> Option<Paired> {
        match self.sas.confirmation() {
            Confirmation::Pending => Some(self.paired(true)),
            Confirmation::Complete if !self.reported => Some(self.paired(false)),
            _ => None,
        }
    }

    fn paired(&self, pending: bool) -> Paired {
        Paired {
            peer_cert: self.cert.clone(),
            fingerprint: self.fp,
            name: self.sas.peer_name().unwrap_or_default().to_owned(),
            pending,
        }
    }

    fn take_complete(&mut self) -> Option<Paired> {
        if self.reported || self.sas.confirmation() != Confirmation::Complete {
            return None;
        }
        self.reported = true;
        Some(self.paired(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cert(bytes: &'static [u8]) -> CertificateDer<'static> {
        CertificateDer::from(bytes)
    }

    #[test]
    fn approval_requires_local_window_and_returns_exact_der_once() {
        let now = Instant::now();
        let mut state = Pairing::default();
        assert!(state.offer(cert(b"abc"), now).is_none());
        state.open(now);
        let prompt = state.offer(cert(b"abc"), now).unwrap();
        assert!(state.offer(cert(b"other"), now).is_none());
        // SHA-256("abc"), independently known.
        let expected = [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ];
        assert_eq!(prompt.fingerprint, expected);
        assert_eq!(state.approve(&prompt, &expected, now), Some(cert(b"abc")));
        assert!(state.approve(&prompt, &expected, now).is_none());
    }

    #[test]
    fn denial_expiry_and_replacement_invalidate_old_prompts() {
        let now = Instant::now();
        let mut state = Pairing::default();
        state.open(now);
        let old = state.offer(cert(b"a"), now).unwrap();
        state.cancel();
        assert!(state.approve(&old, &old.fingerprint, now).is_none());
        state.open(now);
        let current = state.offer(cert(b"a"), now).unwrap();
        assert!(state.approve(&old, &old.fingerprint, now).is_none());
        assert!(state.approve(&current, &[0; 32], now).is_none());
        assert!(state.approve(&current, &current.fingerprint, now).is_none());
        state.open(now);
        let late = state.offer(cert(b"a"), now + PAIRING_WINDOW / 2).unwrap();
        assert!(state
            .approve(&late, &late.fingerprint, now + PAIRING_WINDOW)
            .is_none());
        state.open(now);
        assert!(state.offer(cert(b"a"), now + PAIRING_WINDOW).is_none());
    }

    #[test]
    fn deny_applies_only_to_the_current_unexpired_prompt() {
        let now = Instant::now();
        let mut state = Pairing::default();
        state.open(now);
        let old = state.offer(cert(b"a"), now).unwrap();
        state.open(now);
        let current = state.offer(cert(b"a"), now).unwrap();
        assert!(!state.deny(&old, now));
        assert!(state.deny(&current, now));
        assert!(state.approve(&current, &current.fingerprint, now).is_none());
        assert!(state.offer(cert(b"a"), now).is_none());
        state.open(now);
        let expired = state.offer(cert(b"a"), now).unwrap();
        assert!(!state.deny(&expired, now + PAIRING_WINDOW));
    }

    #[test]
    fn malformed_sizes_close_the_window() {
        let now = Instant::now();
        let mut state = Pairing::default();
        for bytes in [vec![], vec![0; MAX_CERTIFICATE_BYTES + 1]] {
            state.open(now);
            assert!(state.offer(bytes.into(), now).is_none());
            assert!(state.offer(cert(b"valid size"), now).is_none());
        }
    }

    // ---- PairingWindow / OutboundPairing ----

    use crate::pair_sas::{encode_pair, PairAbortReason as Why};
    use crate::testkit::ws11::{connect, fake_cert, new_window, pump, start, window_cert, Conn};

    const SEC: Duration = Duration::from_secs(1);

    fn busy() -> Abort {
        Abort::local(Why::Busy)
    }

    fn opened(t0: Instant) -> PairingWindow {
        let mut win = new_window();
        win.open(t0).unwrap();
        win
    }

    fn attempts(win: &mut PairingWindow, now: Instant) -> Option<u8> {
        match win.state(now) {
            WindowState::Open { attempts_left, .. } => Some(attempts_left),
            WindowState::Closed(_) => None,
        }
    }

    /// Advance until both sides have a code and the window has a candidate.
    fn to_candidate(win: &mut PairingWindow, tag: u8, t: Instant) -> Conn {
        let mut c = connect(win, tag, t).unwrap();
        let p = start(&mut c, win, t);
        assert!(p.win_prompt.is_some() && p.out_prompt.is_some(), "{p:?}");
        assert!(p.win_err.is_none() && p.out_err.is_none());
        c
    }

    #[test]
    fn end_to_end_pairing_succeeds_with_same_code() {
        let t0 = Instant::now();
        let mut win = opened(t0);
        let mut c = connect(&mut win, 1, t0).unwrap();
        let p = start(&mut c, &mut win, t0);
        let (wv, ov) = (p.win_prompt.unwrap(), p.out_prompt.unwrap());
        assert_eq!(wv.code, ov.code);
        assert!(!wv.initiator && ov.initiator);
        assert_eq!(wv.fingerprint, fingerprint(&fake_cert(1)));
        assert_eq!(ov.fingerprint, fingerprint(&window_cert()));
        assert_eq!(win.candidate().unwrap(), (c.id, wv));
        assert_eq!(c.out.candidate().unwrap(), ov);
        // Responder approves first, followed by the initiator.
        let d = win.decide(c.id, true, t0).unwrap();
        assert_eq!(
            win.state(t0),
            WindowState::Closed(Some(CloseReason::Paired))
        );
        let p = pump(&mut c, &mut win, vec![], d.send, t0);
        assert!(p.out_paired.is_none() && p.win_paired.is_none());
        let d = c.out.decide(true, t0).unwrap();
        let p = pump(&mut c, &mut win, d.send, vec![], t0);
        let (wp, op) = (p.win_paired.unwrap(), p.out_paired.unwrap());
        assert!(!wp.pending && !op.pending);
        assert_eq!(wp.peer_cert, fake_cert(1));
        assert_eq!(op.peer_cert, window_cert());
        assert_eq!(wp.fingerprint, fingerprint(&fake_cert(1)));
        assert_eq!(wp.name, "perangkat-1");
        assert_eq!(op.name, "tujuan");
        // The result was already reported. A later disconnect must not repeat it.
        assert_eq!(win.disconnected(c.id, t0), None);
        assert_eq!(c.out.disconnected(), None);
    }

    #[test]
    fn user_rejection_closes_window_rejected_without_pairing() {
        let t0 = Instant::now();
        // Responder rejects.
        let mut win = opened(t0);
        let mut c = to_candidate(&mut win, 1, t0);
        let abort = win.decide(c.id, false, t0).unwrap_err();
        assert_eq!(abort, Abort::local(Why::UserRejected));
        assert_eq!(
            win.state(t0),
            WindowState::Closed(Some(CloseReason::Rejected))
        );
        assert!(win.candidate().is_none());
        let p = pump(&mut c, &mut win, vec![], vec![abort.to_send().unwrap()], t0);
        assert_eq!(p.out_err, Some(Abort::remote(Why::UserRejected)));
        assert!(p.out_paired.is_none() && p.win_paired.is_none());
        assert_eq!(c.out.disconnected(), None);
        // Responder approved but the initiator rejects.
        let mut win = opened(t0);
        let mut c = to_candidate(&mut win, 1, t0);
        let d = win.decide(c.id, true, t0).unwrap();
        assert_eq!(
            win.state(t0),
            WindowState::Closed(Some(CloseReason::Paired))
        );
        pump(&mut c, &mut win, vec![], d.send, t0);
        let abort = c.out.decide(false, t0).unwrap_err();
        assert_eq!(abort, Abort::local(Why::UserRejected));
        let p = pump(&mut c, &mut win, vec![abort.to_send().unwrap()], vec![], t0);
        assert_eq!(p.win_err, Some(Abort::remote(Why::UserRejected)));
        assert!(p.win_paired.is_none() && p.out_paired.is_none());
        assert_eq!(
            win.state(t0),
            WindowState::Closed(Some(CloseReason::Rejected))
        );
        assert_eq!(win.disconnected(c.id, t0), None);
        // Initiator rejects before the responder decides. Release the candidate and close as
        // `Rejected` for rejection on either side.
        let mut win = opened(t0);
        let mut c = to_candidate(&mut win, 1, t0);
        let abort = c.out.decide(false, t0).unwrap_err();
        let p = pump(&mut c, &mut win, vec![abort.to_send().unwrap()], vec![], t0);
        assert_eq!(p.win_err, Some(Abort::remote(Why::UserRejected)));
        assert!(p.win_paired.is_none() && p.out_paired.is_none());
        assert!(win.candidate().is_none());
        assert_eq!(
            win.state(t0),
            WindowState::Closed(Some(CloseReason::Rejected))
        );
        assert_eq!(win.disconnected(c.id, t0), None);
    }

    #[test]
    fn window_expires_after_sixty_seconds() {
        let t0 = Instant::now();
        let mut win = opened(t0);
        assert!(matches!(win.state(t0 + 59 * SEC), WindowState::Open { .. }));
        assert_eq!(win.next_deadline(), Some(t0 + PAIRING_WINDOW));
        assert_eq!(
            win.state(t0 + PAIRING_WINDOW),
            WindowState::Closed(Some(CloseReason::Expired))
        );
        assert_eq!(win.next_deadline(), None);
        // Commit after 60 seconds returns Busy.
        let mut win = opened(t0);
        let c = connect(&mut win, 1, t0).unwrap();
        let err = win
            .step(c.id, c.commit.clone(), t0 + PAIRING_WINDOW)
            .unwrap_err();
        assert_eq!(err, busy());
        assert_eq!(attempts(&mut win, t0), None);
        // Accept after 60 seconds returns Busy.
        let mut win = opened(t0);
        assert_eq!(
            connect(&mut win, 2, t0 + PAIRING_WINDOW).err(),
            Some(busy())
        );
        // Without a separate dialog deadline, the pair/1 candidate expires at 60 seconds.
        let mut win = opened(t0);
        let c = to_candidate(&mut win, 1, t0);
        assert!(win.poll(t0 + 59 * SEC).is_empty());
        assert_eq!(win.next_deadline(), Some(t0 + PAIRING_WINDOW));
        assert_eq!(
            win.poll(t0 + PAIRING_WINDOW),
            vec![(c.id, Abort::local(Why::Timeout))]
        );
        assert_eq!(
            win.state(t0 + PAIRING_WINDOW),
            WindowState::Closed(Some(CloseReason::Expired))
        );
        assert!(win.candidate().is_none());
        // Approval fails after expiration.
        let mut win = opened(t0);
        let c = to_candidate(&mut win, 1, t0);
        let err = win.decide(c.id, true, t0 + PAIRING_WINDOW).unwrap_err();
        assert_eq!(err, Abort::local(Why::Timeout));
        assert_eq!(
            win.state(t0),
            WindowState::Closed(Some(CloseReason::Expired))
        );
    }

    #[test]
    fn only_the_dialog_survives_admission_expiry() {
        let t0 = Instant::now();
        let mut win = opened(t0);
        let prompt = t0 + 59 * SEC;
        let idle = connect(&mut win, 1, prompt).unwrap();
        let stalled = connect(&mut win, 2, prompt).unwrap();
        win.step(stalled.id, stalled.commit, prompt).unwrap();
        let mut c = to_candidate(&mut win, 3, prompt);
        let deadline = prompt + 120 * SEC;
        assert!(!win.set_candidate_deadline(stalled.id, prompt, deadline));
        assert!(win.set_candidate_deadline(c.id, prompt, deadline));
        let closed = t0 + PAIRING_WINDOW;
        assert_eq!(win.next_deadline(), Some(closed));
        assert_eq!(
            win.poll(closed),
            vec![(stalled.id, Abort::local(Why::Timeout))]
        );
        assert_eq!(
            win.state(closed),
            WindowState::Closed(Some(CloseReason::Expired))
        );
        assert_eq!(win.next_deadline(), Some(deadline));
        assert_eq!(win.open(closed), Err(OpenError::CandidateWaiting));
        assert_eq!(connect(&mut win, 4, closed).err(), Some(busy()));
        assert_eq!(win.step(idle.id, idle.commit, closed).unwrap_err(), busy());

        // The initiator chooses features after admission closes. The responder's review takes
        // longer than the time left for comparing codes.
        let review = closed + 90 * SEC;
        let sent = c.out.decide(true, review).unwrap();
        assert!(win.set_candidate_deadline(c.id, review, review + 120 * SEC));
        assert!(win.poll(deadline).is_empty());
        let confirmed = win.decide(c.id, true, deadline).unwrap();
        let p = pump(&mut c, &mut win, sent.send, confirmed.send, deadline);
        assert!(!p.win_paired.unwrap().pending && !p.out_paired.unwrap().pending);
        assert_eq!(
            win.state(deadline),
            WindowState::Closed(Some(CloseReason::Paired))
        );
    }

    #[test]
    fn a_late_review_cannot_revive_an_expired_candidate() {
        let t0 = Instant::now();
        let mut win = opened(t0);
        let c = to_candidate(&mut win, 1, t0);
        let early = t0 + 5 * SEC;
        assert!(win.set_candidate_deadline(c.id, t0, early));
        assert_eq!(win.next_deadline(), Some(early));
        let late = t0 + 120 * SEC;
        assert!(!win.set_candidate_deadline(c.id, early, late));
        assert_eq!(win.poll(early), vec![(c.id, Abort::local(Why::Timeout))]);
        assert_eq!(attempts(&mut win, early), Some(2));
        assert_eq!(win.next_deadline(), Some(t0 + PAIRING_WINDOW));

        let next = to_candidate(&mut win, 2, early);
        assert!(!win.set_candidate_deadline(c.id, early, late));
        assert!(win.set_candidate_deadline(next.id, early, late));
        assert_eq!(
            win.decide(next.id, true, late).unwrap_err(),
            Abort::local(Why::Timeout)
        );
        assert!(win.candidate().is_none());
        assert!(win.poll(late).is_empty());
        assert_eq!(win.next_deadline(), None);
    }

    #[test]
    fn close_or_decline_still_cancels_an_extended_dialog() {
        let t0 = Instant::now();
        let now = t0 + PAIRING_WINDOW;
        for reason in [CloseReason::Cancelled, CloseReason::Rejected] {
            let mut win = opened(t0);
            let c = to_candidate(&mut win, 1, t0);
            assert!(win.set_candidate_deadline(c.id, t0, now + SEC));
            if reason == CloseReason::Cancelled {
                win.close(now);
                assert_eq!(win.poll(now), vec![(c.id, busy())]);
            } else {
                assert_eq!(
                    win.decide(c.id, false, now).unwrap_err(),
                    Abort::local(Why::UserRejected)
                );
            }
            assert_eq!(win.state(now), WindowState::Closed(Some(reason)));
            assert!(win.candidate().is_none());
            assert_eq!(win.disconnected(c.id, now), None);
        }
    }

    #[test]
    fn fourth_attempt_is_refused_without_charge() {
        let t0 = Instant::now();
        let mut win = opened(t0);
        // Sessions four and five entered before the quota ran out.
        let mut late = [
            connect(&mut win, 40, t0).unwrap(),
            connect(&mut win, 41, t0).unwrap(),
        ];
        // Three attempts end in Mismatch, Mismatch and Timeout.
        for tag in 1..=3u8 {
            let mut c = connect(&mut win, tag, t0).unwrap();
            let commit = c.commit.clone();
            let nonce = win.step(c.id, commit, t0).unwrap().send;
            assert!(matches!(nonce[0], PairMsg::Nonce { .. }));
            assert_eq!(attempts(&mut win, t0), Some(3 - tag));
            if tag < 3 {
                let reveal = c.out.step(nonce[0].clone(), t0).unwrap().send;
                let PairMsg::Reveal { nonce: n } = reveal[0] else {
                    panic!()
                };
                let mut bad = n;
                bad[0] ^= 1;
                let err = win
                    .step(c.id, PairMsg::Reveal { nonce: bad }, t0)
                    .unwrap_err();
                assert_eq!(err, Abort::local(Why::Mismatch));
            } else {
                assert_eq!(
                    win.poll(t0 + 2 * SEC),
                    vec![(c.id, Abort::local(Why::Timeout))]
                );
            }
        }
        assert_eq!(
            win.state(t0),
            WindowState::Closed(Some(CloseReason::AttemptsExhausted))
        );
        for c in late.iter_mut() {
            let commit = c.commit.clone();
            assert_eq!(win.step(c.id, commit, t0).unwrap_err(), busy());
        }
        assert_eq!(connect(&mut win, 42, t0).err(), Some(busy()));
    }

    #[test]
    fn disconnect_after_nonce_charges_but_before_commit_does_not() {
        let t0 = Instant::now();
        let mut win = opened(t0);
        let c = connect(&mut win, 1, t0).unwrap();
        assert_eq!(attempts(&mut win, t0), Some(3));
        assert_eq!(win.disconnected(c.id, t0), None);
        assert_eq!(attempts(&mut win, t0), Some(3));
        let c = connect(&mut win, 2, t0).unwrap();
        let commit = c.commit.clone();
        let out = win.step(c.id, commit, t0).unwrap();
        assert!(matches!(out.send[0], PairMsg::Nonce { .. }));
        assert_eq!(attempts(&mut win, t0), Some(2));
        assert_eq!(win.disconnected(c.id, t0), None);
        assert_eq!(attempts(&mut win, t0), Some(2));
        // An invalid Commit with the wrong version costs no attempt.
        let c = connect(&mut win, 3, t0).unwrap();
        let bad = PairMsg::Commit {
            version: 99,
            name: "x".into(),
            commit: [0; 32],
        };
        assert!(win.step(c.id, bad, t0).is_err());
        assert_eq!(attempts(&mut win, t0), Some(2));
        // Any other initial message discards the session without charging an attempt.
        let c = connect(&mut win, 4, t0).unwrap();
        assert!(win.step(c.id, PairMsg::Confirm, t0).is_err());
        assert_eq!(attempts(&mut win, t0), Some(2));
        assert_eq!(win.step(c.id, PairMsg::Confirm, t0).unwrap_err(), proto());
    }

    fn proto() -> Abort {
        Abort::local(Why::Protocol)
    }

    #[test]
    fn many_concurrent_sessions_never_yield_more_than_three_nonces() {
        let t0 = Instant::now();
        for order in 0..3 {
            let mut win = opened(t0);
            let mut conns: Vec<Conn> = (1..=MAX_INBOUND_SESSIONS as u8)
                .map(|t| connect(&mut win, t, t0).unwrap())
                .collect();
            assert_eq!(connect(&mut win, 99, t0).err(), Some(busy()));
            match order {
                0 => {}
                1 => conns.reverse(),
                _ => conns.rotate_left(3),
            }
            let mut nonces = 0;
            for c in conns.iter_mut() {
                let commit = c.commit.clone();
                match win.step(c.id, commit, t0) {
                    Ok(p) => {
                        nonces += p
                            .send
                            .iter()
                            .filter(|m| matches!(m, PairMsg::Nonce { .. }))
                            .count();
                    }
                    Err(a) => assert_eq!(a, busy()),
                }
            }
            assert_eq!(nonces, MAX_ATTEMPTS as usize, "order {order}");
            assert_eq!(attempts(&mut win, t0), Some(0));
        }
        // Advance sessions in order until a candidate appears. Only one gets Nonce and the rest
        // get Busy.
        let mut win = opened(t0);
        let mut conns: Vec<Conn> = (1..=4).map(|t| connect(&mut win, t, t0).unwrap()).collect();
        let mut nonces = 0;
        for c in conns.iter_mut() {
            let p = start(c, &mut win, t0);
            nonces += p
                .win_sent
                .iter()
                .filter(|m| matches!(m, PairMsg::Nonce { .. }))
                .count();
        }
        // Once a candidate exists, further Commit messages receive Busy at no cost.
        assert_eq!(nonces, 1);
        assert_eq!(attempts(&mut win, t0), Some(2));
        assert!(win.candidate().is_some());
    }

    #[test]
    fn second_candidate_does_not_displace_the_waiting_one() {
        let t0 = Instant::now();
        let mut win = opened(t0);
        let mut c1 = connect(&mut win, 1, t0).unwrap();
        let mut c2 = connect(&mut win, 2, t0).unwrap();
        let mut reveals = vec![];
        for c in [&mut c1, &mut c2] {
            let nonce = win.step(c.id, c.commit.clone(), t0).unwrap().send;
            reveals.push(c.out.step(nonce[0].clone(), t0).unwrap().send);
        }
        assert_eq!(attempts(&mut win, t0), Some(1));
        let p1 = win.step(c1.id, reveals[0][0].clone(), t0).unwrap();
        let first = p1.prompt.unwrap();
        let err = win.step(c2.id, reveals[1][0].clone(), t0).unwrap_err();
        assert_eq!(err, busy());
        assert_eq!(win.candidate(), Some((c1.id, first)));
        assert_eq!(attempts(&mut win, t0), Some(1)); // The charge for session two remains.
                                                     // The first candidate can still be approved.
        let d = win.decide(c1.id, true, t0).unwrap();
        assert_eq!(d.send, vec![PairMsg::Confirm]);
        assert_eq!(
            win.state(t0),
            WindowState::Closed(Some(CloseReason::Paired))
        );
    }

    #[test]
    fn disconnect_between_confirms_yields_pending_only_for_the_confirmed_side() {
        let t0 = Instant::now();
        // `pending` requires both confirmations. Deliver the initiator's Confirm, drop the
        // responder's Confirm and Ack, then disconnect.
        let mut win = opened(t0);
        let mut c = to_candidate(&mut win, 1, t0);
        let o = c.out.decide(true, t0).unwrap();
        pump(&mut c, &mut win, o.send, vec![], t0);
        let _lost = win.decide(c.id, true, t0).unwrap();
        let pending = win.disconnected(c.id, t0).unwrap();
        assert!(pending.pending);
        assert_eq!(pending.peer_cert, fake_cert(1));
        assert_eq!(c.out.disconnected(), None);
        // Reverse the roles. Deliver the responder's Confirm and drop the initiator's before
        // disconnecting.
        let mut win = opened(t0);
        c = to_candidate(&mut win, 1, t0);
        let d = win.decide(c.id, true, t0).unwrap();
        pump(&mut c, &mut win, vec![], d.send, t0);
        c.out.decide(true, t0).unwrap();
        assert_eq!(win.disconnected(c.id, t0), None);
        let pending = c.out.disconnected().unwrap();
        assert!(pending.pending);
        assert_eq!(pending.peer_cert, window_cert());
        // Local confirmation alone creates no entry if peer Confirm never arrives.
        let mut win = opened(t0);
        c = to_candidate(&mut win, 1, t0);
        win.decide(c.id, true, t0).unwrap();
        assert_eq!(win.disconnected(c.id, t0), None);
        c.out.decide(true, t0).unwrap();
        assert_eq!(c.out.disconnected(), None);
        // Reject a repeated decision after confirmation without discarding the session.
        let mut win = opened(t0);
        c = to_candidate(&mut win, 1, t0);
        let o = c.out.decide(true, t0).unwrap();
        pump(&mut c, &mut win, o.send, vec![], t0);
        win.decide(c.id, true, t0).unwrap();
        assert_eq!(win.decide(c.id, true, t0).unwrap_err(), proto_abort());
        assert_eq!(win.decide(c.id, false, t0).unwrap_err(), proto_abort());
        assert!(win.disconnected(c.id, t0).unwrap().pending);
        // A disconnect before the decision frees the slot and leaves the window open.
        let mut win = opened(t0);
        let c = to_candidate(&mut win, 1, t0);
        assert_eq!(win.disconnected(c.id, t0), None);
        assert!(win.candidate().is_none());
        assert_eq!(attempts(&mut win, t0), Some(2));
        win.open(t0 + SEC).unwrap();
    }

    /// One Mismatch after a valid Commit and corrupt Reveal.
    fn fail_attempt(win: &mut PairingWindow, tag: u8, t: Instant) {
        let mut c = connect(win, tag, t).unwrap();
        let commit = c.commit.clone();
        let nonce = win.step(c.id, commit, t).unwrap().send;
        let reveal = c.out.step(nonce[0].clone(), t).unwrap().send;
        let PairMsg::Reveal { nonce: mut n } = reveal[0] else {
            panic!()
        };
        n[0] ^= 1;
        let err = win.step(c.id, PairMsg::Reveal { nonce: n }, t).unwrap_err();
        assert_eq!(err, Abort::local(Why::Mismatch));
    }

    #[test]
    fn old_confirmed_session_does_not_block_attempts_exhausted() {
        // m-1. Local approval in window one with a silent peer. Window two uses all three
        // attempts.
        let t0 = Instant::now();
        let mut win = opened(t0);
        let old = to_candidate(&mut win, 1, t0);
        win.decide(old.id, true, t0).unwrap();
        win.open(t0 + SEC).unwrap();
        for tag in 10..13u8 {
            fail_attempt(&mut win, tag, t0 + SEC);
        }
        assert_eq!(
            win.state(t0 + SEC),
            WindowState::Closed(Some(CloseReason::AttemptsExhausted))
        );
    }

    #[test]
    fn paired_close_reason_is_relabelled_when_pairing_fails() {
        // m-2. A peer disconnect after local approval but before Confirm yields Failed.
        let t0 = Instant::now();
        let mut win = opened(t0);
        let c = to_candidate(&mut win, 1, t0);
        win.decide(c.id, true, t0).unwrap();
        assert_eq!(win.disconnected(c.id, t0), None);
        assert_eq!(
            win.state(t0),
            WindowState::Closed(Some(CloseReason::Failed))
        );
        // Peer aborts other than rejection yield Failed.
        let mut win = opened(t0);
        let c = to_candidate(&mut win, 1, t0);
        win.decide(c.id, true, t0).unwrap();
        let abort = Abort::local(Why::Mismatch).to_send().unwrap();
        assert_eq!(
            win.step(c.id, abort, t0).unwrap_err(),
            Abort::remote(Why::Mismatch)
        );
        assert_eq!(
            win.state(t0),
            WindowState::Closed(Some(CloseReason::Failed))
        );
        // Pending trust after receiving peer Confirm keeps the Paired label.
        let mut win = opened(t0);
        let mut c = to_candidate(&mut win, 1, t0);
        let o = c.out.decide(true, t0).unwrap();
        pump(&mut c, &mut win, o.send, vec![], t0);
        win.decide(c.id, true, t0).unwrap();
        assert!(win.disconnected(c.id, t0).unwrap().pending);
        assert_eq!(
            win.state(t0),
            WindowState::Closed(Some(CloseReason::Paired))
        );
    }

    #[test]
    fn debug_output_hides_the_code() {
        // m-4. Debug output omits the SAS code.
        let t0 = Instant::now();
        let mut win = opened(t0);
        to_candidate(&mut win, 1, t0);
        let (_, view) = win.candidate().unwrap();
        assert_eq!(format!("{:?}", view.code), "SasCode(******)");
        assert!(!format!("{view:?}").contains(&view.code.digits()));
    }

    #[test]
    fn idle_panel_never_reopens_the_window() {
        let t0 = Instant::now();
        let mut never = new_window();
        let mut opened_once = opened(t0);
        let c = connect(&mut opened_once, 1, t0).unwrap();
        opened_once.poll(t0 + PAIRING_WINDOW);
        let commit = c.commit.clone();
        let _ = opened_once.step(c.id, commit, t0 + PAIRING_WINDOW);
        for s in 0..=300u64 {
            let now = t0 + PAIRING_WINDOW + SEC * s as u32;
            assert_eq!(never.state(now), WindowState::Closed(None));
            assert!(never.poll(now).is_empty());
            assert_eq!(connect(&mut never, 2, now).err(), Some(busy()));
            assert_eq!(never.next_deadline(), None);
            assert_eq!(
                opened_once.state(now),
                WindowState::Closed(Some(CloseReason::Expired))
            );
            assert!(opened_once.poll(now).is_empty());
            assert_eq!(connect(&mut opened_once, 3, now).err(), Some(busy()));
            assert_eq!(opened_once.disconnected(InboundId(77), now), None);
            assert_eq!(
                opened_once
                    .step(InboundId(77), PairMsg::Confirm, now)
                    .unwrap_err(),
                proto()
            );
            // An old session still receives Busy for Commit and is then discarded.
            assert!(opened_once.step(c.id, c.commit.clone(), now).is_err());
        }
    }

    #[test]
    fn open_while_candidate_waits_is_refused_without_effect() {
        let t0 = Instant::now();
        let mut win = opened(t0);
        let c = to_candidate(&mut win, 1, t0);
        let before = win.candidate().unwrap();
        let state = win.state(t0);
        assert_eq!(win.open(t0 + SEC), Err(OpenError::CandidateWaiting));
        assert_eq!(win.candidate().unwrap(), before);
        assert_eq!(win.state(t0 + SEC), state);
        // The candidate can still be approved.
        assert!(win.decide(c.id, true, t0 + SEC).is_ok());
        // Without a candidate, reopen for 60 seconds with fresh quota. Old sessions receive Busy.
        let mut win = opened(t0);
        let c = connect(&mut win, 1, t0).unwrap();
        win.step(c.id, c.commit.clone(), t0).unwrap();
        assert_eq!(attempts(&mut win, t0), Some(2));
        let t1 = t0 + 30 * SEC;
        win.open(t1).unwrap();
        assert_eq!(
            win.state(t1),
            WindowState::Open {
                until: t1 + PAIRING_WINDOW,
                attempts_left: MAX_ATTEMPTS
            }
        );
        assert_eq!(win.poll(t1), vec![(c.id, busy())]);
    }

    #[test]
    fn reveal_deadline_expires_via_poll_and_keeps_the_charge() {
        let t0 = Instant::now();
        let mut win = opened(t0);
        let c = connect(&mut win, 1, t0).unwrap();
        win.step(c.id, c.commit.clone(), t0).unwrap();
        assert_eq!(win.next_deadline(), Some(t0 + REVEAL));
        assert!(win.poll(t0 + REVEAL - Duration::from_millis(1)).is_empty());
        assert_eq!(
            win.poll(t0 + REVEAL),
            vec![(c.id, Abort::local(Why::Timeout))]
        );
        assert!(win.poll(t0 + REVEAL).is_empty());
        assert_eq!(attempts(&mut win, t0 + REVEAL), Some(2));
        assert_eq!(win.disconnected(c.id, t0 + REVEAL), None);
        // A late Reveal through step also yields Timeout.
        let mut win = opened(t0);
        let mut c = connect(&mut win, 1, t0).unwrap();
        let nonce = win.step(c.id, c.commit.clone(), t0).unwrap().send;
        let reveal = c.out.step(nonce[0].clone(), t0).unwrap().send;
        let err = win.step(c.id, reveal[0].clone(), t0 + REVEAL).unwrap_err();
        assert_eq!(err, Abort::local(Why::Timeout));
    }

    const REVEAL: Duration = crate::pair_sas::REVEAL_TIMEOUT;

    #[test]
    fn outbound_pairing_does_not_touch_any_window() {
        let t0 = Instant::now();
        let mut ours = new_window();
        // Our device pairs with another window on device 0xA0.
        let mut theirs = opened(t0);
        let mut c = to_candidate(&mut theirs, 1, t0);
        assert_eq!(ours.state(t0), WindowState::Closed(None));
        let d = c.out.decide(true, t0).unwrap();
        pump(&mut c, &mut theirs, d.send, vec![], t0);
        assert_eq!(ours.state(t0), WindowState::Closed(None));
        assert!(ours.candidate().is_none());
        assert!(ours.poll(t0).is_empty());
        assert_eq!(connect(&mut ours, 5, t0).err(), Some(busy()));
    }

    #[test]
    fn accept_validates_certificate_and_ids() {
        let t0 = Instant::now();
        let mut win = opened(t0);
        let mut rng = crate::testkit::ws11::FixedNonces::new([[1; 32]; 4]);
        let empty = CertificateDer::from(vec![]);
        let big = CertificateDer::from(vec![7; MAX_CERTIFICATE_BYTES + 1]);
        for cert in [empty, big, window_cert()] {
            assert_eq!(win.accept(cert, [0; 32], t0, &mut rng).err(), Some(proto()));
        }
        let max = CertificateDer::from(vec![7; MAX_CERTIFICATE_BYTES]);
        assert!(win.accept(max, [0; 32], t0, &mut rng).is_ok());
        let ghost = InboundId(1234);
        assert_eq!(win.step(ghost, PairMsg::Confirm, t0).unwrap_err(), proto());
        assert_eq!(win.decide(ghost, true, t0).unwrap_err(), proto());
        assert_eq!(win.disconnected(ghost, t0), None);
        // Closing sets Cancelled. Poll delivers the abort.
        let c = connect(&mut win, 1, t0).unwrap();
        let fresh = connect(&mut win, 2, t0).unwrap();
        win.step(c.id, c.commit.clone(), t0).unwrap();
        win.close(t0);
        assert_eq!(
            win.state(t0),
            WindowState::Closed(Some(CloseReason::Cancelled))
        );
        let dead: Vec<_> = win.poll(t0).into_iter().map(|(i, a)| (i, a.why)).collect();
        assert!(dead.contains(&(c.id, Why::Busy)) && dead.contains(&(fresh.id, Why::Busy)));
        assert!(win.poll(t0).is_empty());
        assert_eq!(win.step(c.id, PairMsg::Confirm, t0).unwrap_err(), proto());
        // MAX_INBOUND_SESSIONS includes sessions awaiting poll.
        let mut win = opened(t0);
        for t in 1..=MAX_INBOUND_SESSIONS as u8 {
            connect(&mut win, t, t0).unwrap();
        }
        assert_eq!(connect(&mut win, 50, t0).err(), Some(busy()));
    }

    #[test]
    fn every_emitted_message_encodes_within_limit() {
        let t0 = Instant::now();
        let mut win = opened(t0);
        let mut c = connect(&mut win, 1, t0).unwrap();
        assert!(encode_pair(&c.commit).unwrap().len() <= 512);
        let mut all = start(&mut c, &mut win, t0);
        let d = win.decide(c.id, true, t0).unwrap();
        let o = c.out.decide(true, t0).unwrap();
        for m in d
            .send
            .iter()
            .chain(&o.send)
            .chain(&all.win_sent)
            .chain(&all.out_sent)
        {
            assert!(encode_pair(m).unwrap().len() <= 512);
        }
        // Finish through `pump` so it checks every message.
        all = pump(&mut c, &mut win, o.send, d.send, t0);
        assert!(all.win_paired.is_some() && all.out_paired.is_some());
        // A name at the 63-byte limit still passes.
        let mut long = PairingWindow::new(fingerprint(&window_cert()), "n".repeat(200));
        long.open(t0).unwrap();
        let mut c = connect(&mut long, 2, t0).unwrap();
        let p = start(&mut c, &mut long, t0);
        assert_eq!(p.out_prompt.unwrap().name.len(), 63);
    }
}
