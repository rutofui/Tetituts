//! Six-digit pairing (ALPN `pair/1`, K-2 `PairMsg`, D-08). This module provides a
//! message codec and a commit–reveal state machine without I/O.
//!
//! Pairing messages arrive before application authentication. The decoder limits
//! the entire message to [`MAX_PAIR_MSG_BYTES`] (512) and checks the 63-byte
//! `name` limit through `proto::bounded` before allocating a `String`. It rejects
//! trailing bytes and unknown variants. Variant order determines the wire format.
//! All decoding errors use `InvalidData`.
//!
//! # Commit–reveal SAS protocol
//!
//! The initiator `I` dials with `PairWith`. The responder `R` has an open pairing
//! window. `E` is the 32-byte TLS exporter for this connection ([`EXPORTER_PAIR`],
//! empty context). Both sides use the same ordering of SHA-256 certificate
//! fingerprints, with `fp_i` for the initiator and `fp_r` for the responder.
//! Each generates a random 32-byte nonce, `N_i` or `N_r`. The TLS handshake has
//! already established possession of the respective keys before the first message.
//!
//! ## Message order
//!
//! ```text
//! I -> R : Commit  { version, name_i, commit }
//! R -> I : Nonce   { version, name_r, nonce = N_r }
//! I -> R : Reveal  { nonce = N_i }
//! (Both compute the code. Users compare and decide.)
//! X -> Y : Confirm            (user on X accepts)
//! Y -> X : ConfirmAck         (Y has received Confirm and confirmed locally)
//! Any time : Abort { why }
//! ```
//!
//! ## Computation
//!
//! * `commit = SHA-256("tetituts-pair-commit-v1" || E || fp_i || fp_r || N_i)`
//!   ([`COMMIT_LABEL`], [`commitment`]).
//! * `d = SHA-256("tetituts-pair-sas-v1" || E || fp_i || fp_r || N_i || N_r)`.
//!   Display `u64_be(d[0..8]) mod 1_000_000` as six digits with leading zeros
//!   ([`SAS_LABEL`], [`sas_code`], [`SasCode`]).
//! * ASCII labels have no terminator. Fixed input lengths make concatenation
//!   unambiguous.
//!
//! The test vectors use `E` = 00..1f, `fp_i` = 20..3f, `fp_r` = 40..5f and
//! `N_i` = 60..7f, giving `commit` = `2250131786ef...b8aa979a`. For `N_r` =
//! 80..9f the result is `914556`. For `N_r` = `0c 00` followed by 30 zero bytes
//! it is `029303`. The tests cover both cases.
//!
//! ## Transcript
//!
//! The code binds this TLS session (and thus both certificates) via `E`, both
//! fingerprints in role order and both nonces. The commitment binds `E`, the
//! fingerprints and `N_i`. The display name is only metadata. It has no role in
//! the transcript or authorization.
//!
//! ## Roles
//!
//! * At `I`, `new` takes `N_i` and emits `Commit`. On the single `Nonce` message,
//!   save `N_r`, compute the code and emit `Reveal{N_i}`. Never release `N_i`
//!   before receiving `Nonce`.
//! * At `R`, `new` takes `N_r`. On the single `Commit`, save the commitment,
//!   emit `Nonce{N_r}` and start [`REVEAL_TIMEOUT`] (2 s). On `Reveal`, check
//!   `now >= deadline` first, then compare `commitment(E, fp_i, fp_r, N_i)`
//!   to the saved value in constant time. Compute the code only on a match.
//!
//! ## Failures
//!
//! | Condition | Local `PairAbortReason` |
//! |---|---|
//! | `version` in `Commit` or `Nonce` differs from [`PAIR_VERSION`] | `VersionMismatch` |
//! | `Reveal` differs from the commitment | `Mismatch` |
//! | `Reveal` at or after the two-second deadline, or `poll` after expiry | `Timeout` |
//! | Local user declines (`decide(false)`) | `UserRejected` |
//! | Duplicate or out-of-order message, premature `ConfirmAck`, repeated `decide` or decision outside `Compare`, name over 63 bytes | `Protocol` |
//! | Peer sends `Abort{why}` | `Abort::remote(why)` without a reply |
//!
//! The caller handles `Busy` for a closed or full window. Once `Aborted`, every
//! `step`, `decide` or `poll` returns the same `Abort` in `Err`. The UI can no
//! longer show a code because `code()` returns `None`.
//!
//! ## Confirmation
//!
//! During `Compare`, `decide(true)` emits `Confirm` and also `ConfirmAck` if
//! the peer already confirmed. `decide(false)` produces
//! `Abort::local(UserRejected)`. Repeating a local confirmation returns a local
//! protocol error without changing the session. Record the peer's `Confirm`
//! once and reply with `ConfirmAck` if already confirmed locally. Accept an
//! acknowledgement only after sending and receiving `Confirm`. The peer's
//! acknowledgement then completes the transition to `Done`.
//!
//! [`Confirmation`] is `None` until both sides confirm, or after any abort
//! (including remote rejection). Between mutual confirmation and `Done` it is
//! `Pending`. Persist a pending entry if disconnected here
//! (`Paired { pending: true }`). At `Done`, confirmation is `Complete`. Every
//! further message, including `Abort`, returns a local protocol error and
//! leaves both the phase and confirmation unchanged.
//!
//! ## Why commit before revealing
//!
//! An intermediary between `I` and `R` has two TLS sessions with different
//! exporters and fingerprints. The two transcripts would have to produce
//! matching codes. Committing to `N_i` first requires each participant to
//! bind its nonce before learning the other party's hidden nonce. Exporter
//! and fingerprint binding prevent reuse across sessions. The resulting
//! chance of matching the other code is about one in a million per attempt.
//!
//! ## Module boundary
//!
//! `PairingWindow` charges the attempt before releasing `Nonce`, when the
//! initiator would have all the code inputs. The caller supplies `now`.
//! This module performs no I/O, reads no clock and stores no trust records.

use std::io;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::proto::{self, bounded, MAX_NAME_BYTES, MAX_PAIR_MSG_BYTES};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairAbortReason {
    Mismatch,
    Timeout,
    UserRejected,
    Busy,
    VersionMismatch,
    Protocol,
}

/// Pairing message for ALPN `pair/1`. D-08 defines the formulas and message order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairMsg {
    Commit {
        version: u16,
        /// <= [`MAX_NAME_BYTES`].
        #[serde(deserialize_with = "bounded::name")]
        name: String,
        commit: [u8; 32],
    },
    Nonce {
        version: u16,
        /// <= [`MAX_NAME_BYTES`].
        #[serde(deserialize_with = "bounded::name")]
        name: String,
        nonce: [u8; 32],
    },
    Reveal {
        nonce: [u8; 32],
    },
    Confirm,
    ConfirmAck,
    Abort {
        why: PairAbortReason,
    },
}

/// Encode with postcard. Reject output over [`MAX_PAIR_MSG_BYTES`] or a `name` over 63 bytes
/// before sending it to the peer.
pub fn encode_pair(msg: &PairMsg) -> io::Result<Vec<u8>> {
    if let PairMsg::Commit { name, .. } | PairMsg::Nonce { name, .. } = msg {
        if name.len() > MAX_NAME_BYTES {
            return Err(proto::invalid("pair name exceeds 63 bytes"));
        }
    }
    let bytes = postcard::to_stdvec(msg).expect("PairMsg serialization is infallible");
    if bytes.len() > MAX_PAIR_MSG_BYTES {
        return Err(proto::invalid("pair message exceeds MAX_PAIR_MSG_BYTES"));
    }
    Ok(bytes)
}

/// Reject input over [`MAX_PAIR_MSG_BYTES`] before decoding. Also reject trailing bytes, unknown
/// variants, names over 63 bytes and truncated input.
pub fn decode_pair(bytes: &[u8]) -> io::Result<PairMsg> {
    proto::decode_limited(bytes, MAX_PAIR_MSG_BYTES)
}

/// Protocol version in `Commit` and `Nonce`, equal to [`proto::PROTO_VERSION`].
pub const PAIR_VERSION: u16 = proto::PROTO_VERSION;
/// TLS exporter label for `E` with an empty context and 32 bytes of output. WS-30 calls
/// `Connection::exporter(EXPORTER_PAIR, b"")`.
pub const EXPORTER_PAIR: &[u8] = b"EXPORTER-Tetituts-Pair-v1";
/// ASCII commitment label without a terminator.
pub const COMMIT_LABEL: &[u8] = b"tetituts-pair-commit-v1";
/// ASCII SAS label without a terminator.
pub const SAS_LABEL: &[u8] = b"tetituts-pair-sas-v1";
/// Responder's deadline from sending `Nonce` to receiving `Reveal`.
pub const REVEAL_TIMEOUT: Duration = Duration::from_secs(2);

/// Random 32-byte nonce.
pub type PairNonce = [u8; 32];

/// `SHA-256(COMMIT_LABEL || E || fp_i || fp_r || N_i)`.
pub fn commitment(
    exporter: &[u8; 32],
    fp_i: &[u8; 32],
    fp_r: &[u8; 32],
    n_i: &PairNonce,
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(COMMIT_LABEL);
    h.update(exporter);
    h.update(fp_i);
    h.update(fp_r);
    h.update(n_i);
    h.finalize().into()
}

/// Compute `d = SHA-256(SAS_LABEL || E || fp_i || fp_r || N_i || N_r)` and use `u64_be(d[0..8])
/// mod 1_000_000` as the code.
pub fn sas_code(
    exporter: &[u8; 32],
    fp_i: &[u8; 32],
    fp_r: &[u8; 32],
    n_i: &PairNonce,
    n_r: &PairNonce,
) -> SasCode {
    let mut h = Sha256::new();
    h.update(SAS_LABEL);
    h.update(exporter);
    h.update(fp_i);
    h.update(fp_r);
    h.update(n_i);
    h.update(n_r);
    let d: [u8; 32] = h.finalize().into();
    let head = u64::from_be_bytes(d[0..8].try_into().expect("8 bytes"));
    SasCode((head % 1_000_000) as u32)
}

/// Six-digit code (0..=999_999). `Display` pads with leading zeros. `Debug` masks the code as
/// `SasCode(******)` to keep it out of logs.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SasCode(u32);

impl std::fmt::Debug for SasCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SasCode(******)")
    }
}

impl SasCode {
    /// Numeric value (< 1_000_000).
    pub fn value(self) -> u32 {
        self.0
    }
    /// Six digits as text, e.g. `"029303"`.
    pub fn digits(self) -> String {
        format!("{:06}", self.0)
    }
}

impl std::fmt::Display for SasCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:06}", self.0)
    }
}

/// Nonce source. Production uses [`OsNonces`] and tests use `testkit::ws11::FixedNonces`.
pub trait NonceSource {
    fn nonce(&mut self) -> io::Result<PairNonce>;
}

/// OS nonces from `getrandom`.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsNonces;

impl NonceSource for OsNonces {
    fn nonce(&mut self) -> io::Result<PairNonce> {
        let mut n = [0u8; 32];
        getrandom::fill(&mut n).map_err(|_| io::Error::other("could not generate a nonce"))?;
        Ok(n)
    }
}

/// End a pairing session. When `remote` is true the peer sent `PairMsg::Abort` and expects no
/// reply. For a local decision, the caller sends [`Abort::to_send`] before closing the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Abort {
    pub why: PairAbortReason,
    pub remote: bool,
}

impl Abort {
    pub fn local(why: PairAbortReason) -> Self {
        Abort { why, remote: false }
    }
    pub fn remote(why: PairAbortReason) -> Self {
        Abort { why, remote: true }
    }
    /// Message to send to the peer for a local abort only.
    pub fn to_send(&self) -> Option<PairMsg> {
        (!self.remote).then_some(PairMsg::Abort { why: self.why })
    }
}

/// SAS session phase shared by both roles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SasPhase {
    /// Initiator sent `Commit` and awaits `Nonce`.
    AwaitNonce,
    /// Responder awaits `Commit`.
    AwaitCommit,
    /// Responder sent `Nonce` and awaits `Reveal` within [`REVEAL_TIMEOUT`].
    AwaitReveal,
    /// The code is ready. Await the local decision or outstanding peer `Confirm` and `ConfirmAck`
    /// messages.
    Compare,
    /// Both peer messages (`Confirm` and `ConfirmAck`) arrived and we sent our `Confirm`.
    Done,
    /// Terminal state after abort.
    Aborted(Abort),
}

/// Confirmation status for the `Paired { pending }` outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmation {
    /// No pairing until both sides confirm, or after an abort.
    None,
    /// Both sides confirmed. A disconnect before the peer's `ConfirmAck` yields `Paired { pending:
    /// true }`.
    Pending,
    /// Complete pairing with `Paired { pending: false }`.
    Complete,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    Initiator,
    Responder,
}

/// State machine shared by both roles.
struct Core {
    role: Role,
    exporter: [u8; 32],
    fp_self: [u8; 32],
    fp_peer: [u8; 32],
    name: String,
    n_self: PairNonce,
    /// The responder stores the initiator's commitment.
    commit_peer: Option<[u8; 32]>,
    peer_name: Option<String>,
    phase: SasPhase,
    code: Option<SasCode>,
    deadline: Option<Instant>,
    local_confirmed: bool,
    peer_confirmed: bool,
}

fn protocol() -> Abort {
    Abort::local(PairAbortReason::Protocol)
}

impl Core {
    fn new(
        role: Role,
        exporter: [u8; 32],
        fp_self: [u8; 32],
        fp_peer: [u8; 32],
        name: String,
        rng: &mut dyn NonceSource,
    ) -> io::Result<Self> {
        if fp_self == fp_peer {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "pair peer fingerprint equals own",
            ));
        }
        if name.len() > MAX_NAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "pair name exceeds 63 bytes",
            ));
        }
        let n_self = rng.nonce()?;
        Ok(Core {
            role,
            exporter,
            fp_self,
            fp_peer,
            name,
            n_self,
            commit_peer: None,
            peer_name: None,
            phase: match role {
                Role::Initiator => SasPhase::AwaitNonce,
                Role::Responder => SasPhase::AwaitCommit,
            },
            code: None,
            deadline: None,
            local_confirmed: false,
            peer_confirmed: false,
        })
    }

    /// Order (fp_i, fp_r) by role.
    fn fps(&self) -> (&[u8; 32], &[u8; 32]) {
        match self.role {
            Role::Initiator => (&self.fp_self, &self.fp_peer),
            Role::Responder => (&self.fp_peer, &self.fp_self),
        }
    }

    fn abort(&mut self, a: Abort) -> Abort {
        self.phase = SasPhase::Aborted(a);
        self.code = None;
        self.deadline = None;
        a
    }

    fn fail(&mut self, why: PairAbortReason) -> Abort {
        self.abort(Abort::local(why))
    }

    fn check_peer(&mut self, version: u16, name: &str) -> Result<(), Abort> {
        if version != PAIR_VERSION {
            return Err(self.fail(PairAbortReason::VersionMismatch));
        }
        if name.len() > MAX_NAME_BYTES {
            return Err(self.fail(PairAbortReason::Protocol));
        }
        Ok(())
    }

    fn step(&mut self, msg: PairMsg, now: Instant) -> Result<Vec<PairMsg>, Abort> {
        match self.phase {
            SasPhase::Aborted(a) => return Err(a),
            // Preserve both the phase and confirmation() of a completed session.
            SasPhase::Done => return Err(protocol()),
            _ => {}
        }
        if let PairMsg::Abort { why } = msg {
            return Err(self.abort(Abort::remote(why)));
        }
        match (self.role, self.phase, msg) {
            (
                Role::Initiator,
                SasPhase::AwaitNonce,
                PairMsg::Nonce {
                    version,
                    name,
                    nonce,
                },
            ) => {
                self.check_peer(version, &name)?;
                let (fp_i, fp_r) = self.fps();
                self.code = Some(sas_code(&self.exporter, fp_i, fp_r, &self.n_self, &nonce));
                self.peer_name = Some(crate::tailscale::sanitize_name(&name));
                self.phase = SasPhase::Compare;
                Ok(vec![PairMsg::Reveal { nonce: self.n_self }])
            }
            (
                Role::Responder,
                SasPhase::AwaitCommit,
                PairMsg::Commit {
                    version,
                    name,
                    commit,
                },
            ) => {
                self.check_peer(version, &name)?;
                self.commit_peer = Some(commit);
                self.peer_name = Some(crate::tailscale::sanitize_name(&name));
                // Fail closed on overflow by setting the deadline to now for an immediate timeout.
                self.deadline = Some(now.checked_add(REVEAL_TIMEOUT).unwrap_or(now));
                self.phase = SasPhase::AwaitReveal;
                Ok(vec![PairMsg::Nonce {
                    version: PAIR_VERSION,
                    name: self.name.clone(),
                    nonce: self.n_self,
                }])
            }
            (Role::Responder, SasPhase::AwaitReveal, PairMsg::Reveal { nonce }) => {
                if self.deadline.is_some_and(|d| now >= d) {
                    return Err(self.fail(PairAbortReason::Timeout));
                }
                let (fp_i, fp_r) = self.fps();
                let expected = commitment(&self.exporter, fp_i, fp_r, &nonce);
                let commit = self.commit_peer.unwrap_or([0; 32]);
                if !bool::from(expected.ct_eq(&commit)) {
                    return Err(self.fail(PairAbortReason::Mismatch));
                }
                self.code = Some(sas_code(&self.exporter, fp_i, fp_r, &nonce, &self.n_self));
                self.deadline = None;
                self.phase = SasPhase::Compare;
                Ok(Vec::new())
            }
            (_, SasPhase::Compare, PairMsg::Confirm) => {
                if self.peer_confirmed {
                    return Err(self.fail(PairAbortReason::Protocol));
                }
                self.peer_confirmed = true;
                if self.local_confirmed {
                    Ok(vec![PairMsg::ConfirmAck])
                } else {
                    Ok(Vec::new())
                }
            }
            (_, SasPhase::Compare, PairMsg::ConfirmAck) => {
                if !(self.local_confirmed && self.peer_confirmed) {
                    return Err(self.fail(PairAbortReason::Protocol));
                }
                self.phase = SasPhase::Done;
                Ok(Vec::new())
            }
            _ => Err(self.fail(PairAbortReason::Protocol)),
        }
    }

    fn decide(&mut self, accept: bool) -> Result<Vec<PairMsg>, Abort> {
        match self.phase {
            SasPhase::Aborted(a) => return Err(a),
            SasPhase::Done => return Err(protocol()),
            // Reject repeated decisions after local confirmation without changing the session. A
            // local UI error must preserve `Pending`.
            SasPhase::Compare if self.local_confirmed => return Err(protocol()),
            SasPhase::Compare => {}
            _ => return Err(self.fail(PairAbortReason::Protocol)),
        }
        if !accept {
            return Err(self.fail(PairAbortReason::UserRejected));
        }
        self.local_confirmed = true;
        let mut out = vec![PairMsg::Confirm];
        if self.peer_confirmed {
            out.push(PairMsg::ConfirmAck);
        }
        Ok(out)
    }

    fn poll(&mut self, now: Instant) -> Result<(), Abort> {
        match self.phase {
            SasPhase::Aborted(a) => Err(a),
            SasPhase::AwaitReveal if self.deadline.is_some_and(|d| now >= d) => {
                Err(self.fail(PairAbortReason::Timeout))
            }
            _ => Ok(()),
        }
    }

    fn code(&self) -> Option<SasCode> {
        match self.phase {
            SasPhase::Compare | SasPhase::Done => self.code,
            _ => None,
        }
    }

    fn confirmation(&self) -> Confirmation {
        match self.phase {
            SasPhase::Done => Confirmation::Complete,
            SasPhase::Aborted(_) => Confirmation::None,
            // Persist pending trust only after both local and peer confirmation.
            _ if self.local_confirmed && self.peer_confirmed => Confirmation::Pending,
            _ => Confirmation::None,
        }
    }

    fn debug(&self, f: &mut std::fmt::Formatter<'_>, name: &str) -> std::fmt::Result {
        // Omit nonces, E, fingerprints and the code.
        f.debug_struct(name)
            .field("phase", &self.phase)
            .field("local_confirmed", &self.local_confirmed)
            .field("peer_confirmed", &self.peer_confirmed)
            .finish_non_exhaustive()
    }
}

/// Initiator of the outgoing `PairWith` connection.
pub struct SasInitiator {
    core: Core,
}

impl SasInitiator {
    /// Create a session and its initial `Commit`. `fp_self` is fp_i and `fp_peer` is fp_r. Return
    /// `InvalidInput` for equal fingerprints or names over 63 bytes. Propagate RNG errors.
    pub fn new(
        exporter: [u8; 32],
        fp_self: [u8; 32],
        fp_peer: [u8; 32],
        name: String,
        rng: &mut dyn NonceSource,
    ) -> io::Result<(Self, PairMsg)> {
        let core = Core::new(Role::Initiator, exporter, fp_self, fp_peer, name, rng)?;
        let commit = commitment(&core.exporter, &core.fp_self, &core.fp_peer, &core.n_self);
        let msg = PairMsg::Commit {
            version: PAIR_VERSION,
            name: core.name.clone(),
            commit,
        };
        Ok((SasInitiator { core }, msg))
    }
}

impl std::fmt::Debug for SasInitiator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.core.debug(f, "SasInitiator")
    }
}

/// Responder with an open window. The caller (`PairingWindow`) charges the attempt before
/// releasing `Nonce`.
pub struct SasResponder {
    core: Core,
}

impl SasResponder {
    /// `fp_self` is fp_r and `fp_peer` is fp_i. Draw `N_r` from `rng` here.
    pub fn new(
        exporter: [u8; 32],
        fp_self: [u8; 32],
        fp_peer: [u8; 32],
        name: String,
        rng: &mut dyn NonceSource,
    ) -> io::Result<Self> {
        Ok(SasResponder {
            core: Core::new(Role::Responder, exporter, fp_self, fp_peer, name, rng)?,
        })
    }
}

impl std::fmt::Debug for SasResponder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.core.debug(f, "SasResponder")
    }
}

/// Common interface for both roles.
pub trait SasSession {
    /// Process one peer message at monotonic time `now`. A terminal error repeats on all
    /// subsequent calls. In `Done`, any message returns a local protocol error while the phase
    /// stays `Done` and `confirmation()` stays `Complete`.
    fn step(&mut self, msg: PairMsg, now: Instant) -> Result<Vec<PairMsg>, Abort>;
    /// Record one local decision in `Compare`. Approval sends `Confirm` and also `ConfirmAck` if
    /// the peer already confirmed. Rejection returns `Err(Abort::local(UserRejected))`.
    fn decide(&mut self, accept: bool) -> Result<Vec<PairMsg>, Abort>;
    /// Check deadlines without receiving a message. A late `Reveal` times out the responder.
    fn poll(&mut self, now: Instant) -> Result<(), Abort>;
    /// Next deadline for a responder in `AwaitReveal`.
    fn deadline(&self) -> Option<Instant>;
    /// Return the code only in `Compare` or `Done` once the required inputs are verified. The
    /// initiator needs `Nonce` and the responder needs a matching `Reveal`. Return `None` after
    /// `Aborted`.
    fn code(&self) -> Option<SasCode>;
    /// Peer display name from `Commit` or `Nonce`. Never use this metadata for authorization.
    fn peer_name(&self) -> Option<&str>;
    fn phase(&self) -> SasPhase;
    fn confirmation(&self) -> Confirmation;
}

macro_rules! impl_session {
    ($t:ty) => {
        impl SasSession for $t {
            fn step(&mut self, msg: PairMsg, now: Instant) -> Result<Vec<PairMsg>, Abort> {
                self.core.step(msg, now)
            }
            fn decide(&mut self, accept: bool) -> Result<Vec<PairMsg>, Abort> {
                self.core.decide(accept)
            }
            fn poll(&mut self, now: Instant) -> Result<(), Abort> {
                self.core.poll(now)
            }
            fn deadline(&self) -> Option<Instant> {
                match self.core.phase {
                    SasPhase::AwaitReveal => self.core.deadline,
                    _ => None,
                }
            }
            fn code(&self) -> Option<SasCode> {
                self.core.code()
            }
            fn peer_name(&self) -> Option<&str> {
                self.core.peer_name.as_deref()
            }
            fn phase(&self) -> SasPhase {
                self.core.phase
            }
            fn confirmation(&self) -> Confirmation {
                self.core.confirmation()
            }
        }
    };
}

impl_session!(SasInitiator);
impl_session!(SasResponder);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::ws11::{seq32, FixedNonces};
    use sha2::{Digest, Sha256};

    fn all() -> Vec<PairMsg> {
        vec![
            PairMsg::Commit {
                version: 2,
                name: "laptop".into(),
                commit: [7; 32],
            },
            PairMsg::Nonce {
                version: 2,
                name: "x".repeat(63),
                nonce: [9; 32],
            },
            PairMsg::Reveal { nonce: [1; 32] },
            PairMsg::Confirm,
            PairMsg::ConfirmAck,
            PairMsg::Abort {
                why: PairAbortReason::Mismatch,
            },
            PairMsg::Abort {
                why: PairAbortReason::Timeout,
            },
            PairMsg::Abort {
                why: PairAbortReason::UserRejected,
            },
            PairMsg::Abort {
                why: PairAbortReason::Busy,
            },
            PairMsg::Abort {
                why: PairAbortReason::VersionMismatch,
            },
            PairMsg::Abort {
                why: PairAbortReason::Protocol,
            },
        ]
    }

    #[test]
    fn roundtrip_all() {
        for m in all() {
            let b = encode_pair(&m).unwrap();
            assert!(b.len() <= MAX_PAIR_MSG_BYTES);
            assert_eq!(decode_pair(&b).unwrap(), m);
        }
    }

    #[test]
    fn every_truncation_rejected() {
        for m in all() {
            let b = encode_pair(&m).unwrap();
            for n in 0..b.len() {
                assert!(decode_pair(&b[..n]).is_err(), "{m:?} prefix {n}");
            }
        }
    }

    #[test]
    fn trailing_bytes_rejected() {
        for m in all() {
            let mut b = encode_pair(&m).unwrap();
            b.push(0);
            assert!(decode_pair(&b).is_err());
        }
    }

    #[test]
    fn over_512_rejected() {
        let mut b = encode_pair(&PairMsg::Confirm).unwrap();
        b.resize(MAX_PAIR_MSG_BYTES + 1, 0);
        assert!(decode_pair(&b).is_err());
        // Reject an invalid 512-byte message with trailing bytes even at the exact limit.
        b.truncate(MAX_PAIR_MSG_BYTES);
        assert!(decode_pair(&b).is_err());
        assert!(decode_pair(&vec![0u8; 100_000]).is_err());
    }

    #[test]
    fn name_64_rejected() {
        let m = PairMsg::Commit {
            version: 2,
            name: "a".repeat(64),
            commit: [0; 32],
        };
        assert!(encode_pair(&m).is_err());
        // Raw bytes encoded without validation.
        let raw = postcard::to_stdvec(&m).unwrap();
        assert!(decode_pair(&raw).is_err());
        let ok = PairMsg::Commit {
            version: 2,
            name: "a".repeat(63),
            commit: [0; 32],
        };
        assert_eq!(decode_pair(&encode_pair(&ok).unwrap()).unwrap(), ok);
    }

    #[test]
    fn huge_fake_name_len_rejected() {
        // Commit variant (0), version 2, name length u32::MAX and a short payload.
        let mut b = vec![0u8, 2];
        b.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF, 0x0F]);
        b.extend_from_slice(&[b'a'; 100]);
        assert!(decode_pair(&b).is_err());
    }

    #[test]
    fn unknown_variant_rejected() {
        assert!(decode_pair(&[6]).is_err());
        assert!(decode_pair(&[200]).is_err());
        assert!(decode_pair(&[]).is_err());
    }

    // ---------------- SAS protocol ----------------

    const COMMIT_K2: &str = "2250131786ef2633f290cc1e0defa8bf8b6d78b670b7e2ed03b69b92b8aa979a";

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn nr_029303() -> PairNonce {
        let mut n = [0u8; 32];
        n[0] = 0x0c;
        n
    }

    fn proto_err(why: PairAbortReason) -> Abort {
        Abort::local(why)
    }

    struct Pair {
        i: SasInitiator,
        r: SasResponder,
        t0: Instant,
    }

    /// Fresh I/R sessions with E=seq32(0), fp_i=seq32(32), fp_r=seq32(64), N_i=seq32(96) and the
    /// supplied N_r. No messages exchanged yet.
    fn fresh(n_r: PairNonce) -> (SasInitiator, PairMsg, SasResponder) {
        let e = seq32(0);
        let (i, commit) = SasInitiator::new(
            e,
            seq32(32),
            seq32(64),
            "laptop".into(),
            &mut FixedNonces::new([seq32(96)]),
        )
        .unwrap();
        let r = SasResponder::new(
            e,
            seq32(64),
            seq32(32),
            "desktop".into(),
            &mut FixedNonces::new([n_r]),
        )
        .unwrap();
        (i, commit, r)
    }

    /// Advance both sides to Compare.
    fn to_compare(n_r: PairNonce) -> Pair {
        let (mut i, commit, mut r) = fresh(n_r);
        let t0 = Instant::now();
        let nonce = r.step(commit, t0).unwrap();
        assert_eq!(nonce.len(), 1);
        let reveal = i.step(nonce.into_iter().next().unwrap(), t0).unwrap();
        assert_eq!(reveal.len(), 1);
        let out = r
            .step(
                reveal.into_iter().next().unwrap(),
                t0 + Duration::from_millis(5),
            )
            .unwrap();
        assert!(out.is_empty());
        assert_eq!(i.phase(), SasPhase::Compare);
        assert_eq!(r.phase(), SasPhase::Compare);
        Pair { i, r, t0 }
    }

    #[test]
    fn k2_vectors_functions() {
        let (e, fi, fr, ni) = (seq32(0), seq32(32), seq32(64), seq32(96));
        assert_eq!(hex(&commitment(&e, &fi, &fr, &ni)), COMMIT_K2);
        let c = sas_code(&e, &fi, &fr, &ni, &seq32(128));
        assert_eq!(c.value(), 914556);
        assert_eq!(c.digits(), "914556");
        let c = sas_code(&e, &fi, &fr, &ni, &nr_029303());
        assert_eq!(c.value(), 29303);
        assert_eq!(c.digits(), "029303");
        assert_eq!(c.to_string(), "029303");
    }

    #[test]
    fn k2_vectors_through_machine() {
        for (nr, want) in [(seq32(128), "914556"), (nr_029303(), "029303")] {
            let (mut i, commit, mut r) = fresh(nr);
            match &commit {
                PairMsg::Commit {
                    version,
                    name,
                    commit,
                } => {
                    assert_eq!(*version, PAIR_VERSION);
                    assert_eq!(name, "laptop");
                    assert_eq!(hex(commit), COMMIT_K2);
                }
                m => panic!("bukan Commit: {m:?}"),
            }
            let t = Instant::now();
            let nonce = r.step(commit, t).unwrap();
            assert_eq!(r.code(), None, "penjawab belum punya kode sebelum Reveal");
            assert_eq!(r.peer_name(), Some("laptop"));
            let reveal = i.step(nonce[0].clone(), t).unwrap();
            assert_eq!(i.peer_name(), Some("desktop"));
            assert_eq!(i.code().unwrap().digits(), want);
            r.step(reveal[0].clone(), t).unwrap();
            assert_eq!(r.code().unwrap().digits(), want);
        }
    }

    #[test]
    fn mitm_codes_differ_and_cannot_be_chosen() {
        // The two TLS sessions have distinct exporters and fingerprints.
        let (e1, fi, fm1) = (seq32(0), seq32(32), seq32(64)); // I <-> M
        let (e2, fm2, fr) = (seq32(10), seq32(70), seq32(100)); // M <-> R
        let n_i = seq32(96);
        let n_r = seq32(130);
        let n_mi = seq32(160); // Nonce M already committed to R

        // On M↔R, M initiates with a fixed nonce.
        let (mut m_to_r, c2) =
            SasInitiator::new(e2, fm2, fr, "m".into(), &mut FixedNonces::new([n_mi])).unwrap();
        let mut r =
            SasResponder::new(e2, fr, fm2, "r".into(), &mut FixedNonces::new([n_r])).unwrap();
        let t = Instant::now();
        let nonce_r = r.step(c2, t).unwrap();
        let reveal_m = m_to_r.step(nonce_r[0].clone(), t).unwrap();
        r.step(reveal_m[0].clone(), t).unwrap();
        let code_r = r.code().unwrap();

        // On I↔M, for each choice of N_m' given N_r and N_mi, I's fixed N_i stays hidden until M
        // sends Nonce.
        let mut matches = 0u32;
        let mut first_code = None;
        for k in 0u32..2000 {
            let mut h = Sha256::new();
            h.update(k.to_be_bytes());
            h.update(n_r);
            h.update(n_mi);
            let n_m: PairNonce = h.finalize().into();
            let (mut i, _commit) =
                SasInitiator::new(e1, fi, fm1, "i".into(), &mut FixedNonces::new([n_i])).unwrap();
            i.step(
                PairMsg::Nonce {
                    version: PAIR_VERSION,
                    name: "m".into(),
                    nonce: n_m,
                },
                t,
            )
            .unwrap();
            let code_i = i.code().unwrap();
            first_code.get_or_insert(code_i);
            if code_i == code_r {
                matches += 1;
            }
        }
        // These fixed nonces yield different codes. Expect about 0.002 matches across 2,000 trials
        // at 10^-6 per trial.
        assert_ne!(first_code.unwrap(), code_r);
        eprintln!("mitm: {matches}/2000 pilihan menyamai kode sisi lain");
        assert!(matches <= 2, "terlalu banyak kecocokan: {matches}");
    }

    #[test]
    fn initiator_never_leaks_n_i_before_nonce() {
        let n_i = seq32(96);
        let contains = |m: &PairMsg| {
            let b = postcard::to_stdvec(m).unwrap();
            b.windows(32).any(|w| w == n_i)
        };
        let (i0, commit) = SasInitiator::new(
            seq32(0),
            seq32(32),
            seq32(64),
            "a".into(),
            &mut FixedNonces::new([n_i]),
        )
        .unwrap();
        assert!(matches!(commit, PairMsg::Commit { .. }));
        assert!(!contains(&commit), "Commit membocorkan N_i");
        assert!(!format!("{i0:?}").contains("96"), "Debug membocorkan");
        // No message other than a valid Nonce produces output.
        let t = Instant::now();
        let bad = [
            PairMsg::Reveal { nonce: [0; 32] },
            PairMsg::Commit {
                version: PAIR_VERSION,
                name: "x".into(),
                commit: [0; 32],
            },
            PairMsg::Confirm,
            PairMsg::ConfirmAck,
            PairMsg::Nonce {
                version: 1,
                name: "x".into(),
                nonce: [0; 32],
            },
        ];
        for m in bad {
            let (mut i, _) = SasInitiator::new(
                seq32(0),
                seq32(32),
                seq32(64),
                "a".into(),
                &mut FixedNonces::new([n_i]),
            )
            .unwrap();
            assert!(i.step(m, t).is_err());
        }
        // Only a valid Nonce releases N_i.
        let (mut i, _) = SasInitiator::new(
            seq32(0),
            seq32(32),
            seq32(64),
            "a".into(),
            &mut FixedNonces::new([n_i]),
        )
        .unwrap();
        let out = i
            .step(
                PairMsg::Nonce {
                    version: PAIR_VERSION,
                    name: "b".into(),
                    nonce: [5; 32],
                },
                t,
            )
            .unwrap();
        assert_eq!(out, vec![PairMsg::Reveal { nonce: n_i }]);
    }

    #[test]
    fn tampered_reveal_is_mismatch() {
        let (mut i, commit, mut r) = fresh(seq32(128));
        let t = Instant::now();
        let nonce = r.step(commit, t).unwrap();
        let mut reveal = i.step(nonce[0].clone(), t).unwrap();
        if let PairMsg::Reveal { nonce } = &mut reveal[0] {
            nonce[31] ^= 1;
        }
        let e = r.step(reveal[0].clone(), t).unwrap_err();
        assert_eq!(e, proto_err(PairAbortReason::Mismatch));
        assert_eq!(r.code(), None);
        assert_eq!(r.phase(), SasPhase::Aborted(e));
    }

    #[test]
    fn replayed_commit_from_other_session_is_mismatch() {
        // Replay a valid Commit from session E_a to the responder in session E_b.
        let (_, commit_a, _) = fresh(seq32(128));
        let n_i = seq32(96);
        let mut r_b = SasResponder::new(
            seq32(1), // Different E
            seq32(64),
            seq32(32),
            "desktop".into(),
            &mut FixedNonces::new([seq32(128)]),
        )
        .unwrap();
        let t = Instant::now();
        r_b.step(commit_a, t).unwrap();
        // The honest initiator in session A reveals the same N_i.
        let e = r_b.step(PairMsg::Reveal { nonce: n_i }, t).unwrap_err();
        assert_eq!(e, proto_err(PairAbortReason::Mismatch));
    }

    #[test]
    fn out_of_order_is_protocol() {
        let t = Instant::now();
        // Reveal before Commit at the responder
        let (_, _, mut r) = fresh(seq32(128));
        assert_eq!(
            r.step(PairMsg::Reveal { nonce: [0; 32] }, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Reveal before Nonce at the initiator
        let (mut i, _, _) = fresh(seq32(128));
        assert_eq!(
            i.step(PairMsg::Reveal { nonce: [0; 32] }, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Commit sent to the initiator
        let (mut i, commit, _) = fresh(seq32(128));
        assert_eq!(
            i.step(commit.clone(), t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Nonce sent to the responder
        let (_, _, mut r) = fresh(seq32(128));
        let nonce = PairMsg::Nonce {
            version: PAIR_VERSION,
            name: "x".into(),
            nonce: [0; 32],
        };
        assert_eq!(
            r.step(nonce, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Confirm before the code is ready in either role
        let (mut i, commit, mut r) = fresh(seq32(128));
        assert_eq!(
            i.step(PairMsg::Confirm, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        r.step(commit, t).unwrap();
        assert_eq!(
            r.step(PairMsg::Confirm, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
    }

    #[test]
    fn repeated_messages_are_protocol() {
        let t = Instant::now();
        // Duplicate Commit
        let (_, commit, mut r) = fresh(seq32(128));
        r.step(commit.clone(), t).unwrap();
        assert_eq!(
            r.step(commit, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Duplicate Nonce and Reveal
        let (mut i, commit, mut r) = fresh(seq32(128));
        let nonce = r.step(commit, t).unwrap().remove(0);
        let reveal = i.step(nonce.clone(), t).unwrap().remove(0);
        assert_eq!(
            i.step(nonce, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        r.step(reveal.clone(), t).unwrap();
        assert_eq!(
            r.step(reveal, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Duplicate Confirm
        let mut p = to_compare(seq32(128));
        p.r.step(PairMsg::Confirm, p.t0).unwrap();
        assert_eq!(
            p.r.step(PairMsg::Confirm, p.t0).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // The first ConfirmAck succeeds. The duplicate returns Protocol and leaves the session in
        // Done.
        let mut p = to_compare(seq32(128));
        p.i.decide(true).unwrap();
        p.i.step(PairMsg::Confirm, p.t0).unwrap();
        p.i.step(PairMsg::ConfirmAck, p.t0).unwrap();
        assert_eq!(p.i.phase(), SasPhase::Done);
        assert_eq!(
            p.i.step(PairMsg::ConfirmAck, p.t0).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        assert_eq!(p.i.phase(), SasPhase::Done);
        assert_eq!(p.i.confirmation(), Confirmation::Complete);
    }

    #[test]
    fn wrong_version_is_version_mismatch() {
        let t = Instant::now();
        let (_, _, mut r) = fresh(seq32(128));
        let e = r
            .step(
                PairMsg::Commit {
                    version: PAIR_VERSION + 1,
                    name: "x".into(),
                    commit: [0; 32],
                },
                t,
            )
            .unwrap_err();
        assert_eq!(e, proto_err(PairAbortReason::VersionMismatch));
        let (mut i, _, _) = fresh(seq32(128));
        let e = i
            .step(
                PairMsg::Nonce {
                    version: 1,
                    name: "x".into(),
                    nonce: [0; 32],
                },
                t,
            )
            .unwrap_err();
        assert_eq!(e, proto_err(PairAbortReason::VersionMismatch));
        assert_eq!(
            e.to_send(),
            Some(PairMsg::Abort {
                why: PairAbortReason::VersionMismatch
            })
        );
    }

    #[test]
    fn reveal_timeout_boundary() {
        let ms = Duration::from_millis;
        // One millisecond before the deadline succeeds.
        let (mut i, commit, mut r) = fresh(seq32(128));
        let t0 = Instant::now();
        assert_eq!(r.deadline(), None);
        let nonce = r.step(commit, t0).unwrap().remove(0);
        assert_eq!(r.deadline(), Some(t0 + REVEAL_TIMEOUT));
        let reveal = i.step(nonce, t0).unwrap().remove(0);
        r.step(reveal.clone(), t0 + REVEAL_TIMEOUT - ms(1)).unwrap();
        assert_eq!(r.phase(), SasPhase::Compare);
        assert_eq!(r.deadline(), None);
        // At or after the deadline, expect Timeout.
        for late in [ms(0), ms(1), ms(500)] {
            let (mut i, commit, mut r) = fresh(seq32(128));
            let nonce = r.step(commit, t0).unwrap().remove(0);
            let reveal = i.step(nonce, t0).unwrap().remove(0);
            let e = r.step(reveal, t0 + REVEAL_TIMEOUT + late).unwrap_err();
            assert_eq!(e, proto_err(PairAbortReason::Timeout));
            assert_eq!(r.code(), None);
        }
    }

    #[test]
    fn poll_timeout() {
        let (_, commit, mut r) = fresh(seq32(128));
        let t0 = Instant::now();
        r.poll(t0 + REVEAL_TIMEOUT * 10).unwrap(); // No deadline yet
        r.step(commit, t0).unwrap();
        r.poll(t0 + REVEAL_TIMEOUT - Duration::from_millis(1))
            .unwrap();
        let e = r.poll(t0 + REVEAL_TIMEOUT).unwrap_err();
        assert_eq!(e, proto_err(PairAbortReason::Timeout));
        assert_eq!(r.deadline(), None);
        // Terminal state returns the same Abort.
        assert_eq!(r.poll(t0).unwrap_err(), e);
        assert_eq!(r.decide(true).unwrap_err(), e);
        assert_eq!(r.step(PairMsg::Confirm, t0).unwrap_err(), e);
    }

    #[test]
    fn confirm_either_order_completes() {
        // The local initiator confirms first.
        let mut p = to_compare(seq32(128));
        let a = p.i.decide(true).unwrap();
        assert_eq!(a, vec![PairMsg::Confirm]);
        // Still awaiting peer Confirm, so the session is not yet Pending.
        assert_eq!(p.i.confirmation(), Confirmation::None);
        assert_eq!(p.r.confirmation(), Confirmation::None);
        let r_out = p.r.step(a[0].clone(), p.t0).unwrap();
        assert!(r_out.is_empty());
        let b = p.r.decide(true).unwrap();
        assert_eq!(b, vec![PairMsg::Confirm, PairMsg::ConfirmAck]);
        assert_eq!(p.r.confirmation(), Confirmation::Pending);
        let i_out = p.i.step(b[0].clone(), p.t0).unwrap();
        assert_eq!(i_out, vec![PairMsg::ConfirmAck]);
        assert_eq!(p.i.confirmation(), Confirmation::Pending);
        assert!(p.i.step(b[1].clone(), p.t0).unwrap().is_empty());
        assert_eq!(p.i.confirmation(), Confirmation::Complete);
        assert!(p.r.step(i_out[0].clone(), p.t0).unwrap().is_empty());
        assert_eq!(p.r.confirmation(), Confirmation::Complete);
        assert_eq!(p.i.phase(), SasPhase::Done);
        assert_eq!(p.r.phase(), SasPhase::Done);
        assert!(p.i.code().is_some() && p.r.code().is_some());

        // Both sides confirm before either receives a message.
        let mut p = to_compare(seq32(128));
        let a = p.i.decide(true).unwrap();
        let b = p.r.decide(true).unwrap();
        assert_eq!(a, vec![PairMsg::Confirm]);
        assert_eq!(b, vec![PairMsg::Confirm]);
        let i_ack = p.i.step(b[0].clone(), p.t0).unwrap();
        let r_ack = p.r.step(a[0].clone(), p.t0).unwrap();
        assert_eq!(i_ack, vec![PairMsg::ConfirmAck]);
        assert_eq!(r_ack, vec![PairMsg::ConfirmAck]);
        p.i.step(r_ack[0].clone(), p.t0).unwrap();
        p.r.step(i_ack[0].clone(), p.t0).unwrap();
        assert_eq!(p.i.confirmation(), Confirmation::Complete);
        assert_eq!(p.r.confirmation(), Confirmation::Complete);
    }

    #[test]
    fn disconnect_between_confirms_is_pending_vs_none() {
        // Local confirmation alone leaves the status at None.
        let mut p = to_compare(seq32(128));
        p.i.decide(true).unwrap(); // Confirm never arrives.
        assert_eq!(p.i.confirmation(), Confirmation::None);
        assert_eq!(p.r.confirmation(), Confirmation::None);
        // Both sides confirmed. The missing ConfirmAck leaves the session Pending.
        let mut p = to_compare(seq32(128));
        p.i.decide(true).unwrap();
        p.r.decide(true).unwrap();
        p.i.step(PairMsg::Confirm, p.t0).unwrap();
        assert_eq!(p.i.confirmation(), Confirmation::Pending);
        // Reverse the order. Peer Confirm followed by local confirmation also yields Pending.
        let mut p = to_compare(seq32(128));
        p.r.step(PairMsg::Confirm, p.t0).unwrap();
        assert_eq!(p.r.confirmation(), Confirmation::None);
        p.r.decide(true).unwrap();
        assert_eq!(p.r.confirmation(), Confirmation::Pending);
    }

    #[test]
    fn unconditional_confirm_ack_is_protocol() {
        // Neither side has confirmed.
        let mut p = to_compare(seq32(128));
        assert_eq!(
            p.i.step(PairMsg::ConfirmAck, p.t0).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Local confirmation only
        let mut p = to_compare(seq32(128));
        p.i.decide(true).unwrap();
        assert_eq!(
            p.i.step(PairMsg::ConfirmAck, p.t0).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Peer confirmation only
        let mut p = to_compare(seq32(128));
        p.i.step(PairMsg::Confirm, p.t0).unwrap();
        assert_eq!(
            p.i.step(PairMsg::ConfirmAck, p.t0).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        assert_eq!(p.i.confirmation(), Confirmation::None);
    }

    #[test]
    fn peer_user_rejected_after_local_confirm_is_none() {
        let mut p = to_compare(seq32(128));
        p.i.step(PairMsg::Confirm, p.t0).unwrap();
        p.i.decide(true).unwrap();
        assert_eq!(p.i.confirmation(), Confirmation::Pending);
        let e =
            p.i.step(
                PairMsg::Abort {
                    why: PairAbortReason::UserRejected,
                },
                p.t0,
            )
            .unwrap_err();
        assert_eq!(e, Abort::remote(PairAbortReason::UserRejected));
        assert_eq!(e.to_send(), None);
        assert_eq!(p.i.confirmation(), Confirmation::None);
        assert_eq!(p.i.code(), None);
        assert_eq!(p.i.phase(), SasPhase::Aborted(e));
    }

    #[test]
    fn decide_semantics() {
        let mut p = to_compare(seq32(128));
        let e = p.i.decide(false).unwrap_err();
        assert_eq!(e, proto_err(PairAbortReason::UserRejected));
        assert_eq!(
            e.to_send(),
            Some(PairMsg::Abort {
                why: PairAbortReason::UserRejected
            })
        );
        assert_eq!(p.i.confirmation(), Confirmation::None);
        assert_eq!(p.i.decide(true).unwrap_err(), e);
        // Calling decide again after confirmation returns Protocol and preserves the session.
        let mut p = to_compare(seq32(128));
        p.i.step(PairMsg::Confirm, p.t0).unwrap();
        p.i.decide(true).unwrap();
        for again in [true, false] {
            let e = p.i.decide(again).unwrap_err();
            assert_eq!(e, proto_err(PairAbortReason::Protocol));
            assert_eq!(p.i.phase(), SasPhase::Compare);
            assert_eq!(p.i.confirmation(), Confirmation::Pending);
        }
        p.i.step(PairMsg::ConfirmAck, p.t0).unwrap();
        assert_eq!(p.i.confirmation(), Confirmation::Complete);
        // Calling decide outside Compare
        let (mut i, _, mut r) = fresh(seq32(128));
        assert_eq!(
            i.decide(true).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        assert_eq!(
            r.decide(false).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
    }

    #[test]
    fn done_is_sticky() {
        let mut p = to_compare(seq32(128));
        p.i.decide(true).unwrap();
        p.i.step(PairMsg::Confirm, p.t0).unwrap();
        p.i.step(PairMsg::ConfirmAck, p.t0).unwrap();
        for m in [
            PairMsg::Confirm,
            PairMsg::Abort {
                why: PairAbortReason::Mismatch,
            },
            PairMsg::Reveal { nonce: [0; 32] },
        ] {
            assert_eq!(
                p.i.step(m, p.t0).unwrap_err(),
                proto_err(PairAbortReason::Protocol)
            );
            assert_eq!(p.i.phase(), SasPhase::Done);
            assert_eq!(p.i.confirmation(), Confirmation::Complete);
            assert!(p.i.code().is_some());
        }
        assert!(p.i.decide(true).is_err());
        assert_eq!(p.i.phase(), SasPhase::Done);
        p.i.poll(p.t0).unwrap();
    }

    #[test]
    fn remote_abort_is_terminal_and_stable() {
        let t = Instant::now();
        let (mut i, _, mut r) = fresh(seq32(128));
        let abort = PairMsg::Abort {
            why: PairAbortReason::Busy,
        };
        let e = i.step(abort.clone(), t).unwrap_err();
        assert_eq!(e, Abort::remote(PairAbortReason::Busy));
        assert_eq!(e.to_send(), None);
        for _ in 0..3 {
            assert_eq!(i.step(PairMsg::Confirm, t).unwrap_err(), e);
            assert_eq!(i.decide(true).unwrap_err(), e);
            assert_eq!(i.poll(t).unwrap_err(), e);
        }
        assert_eq!(i.code(), None);
        assert_eq!(i.deadline(), None);
        // Peer aborts in AwaitCommit and AwaitReveal. Aborting from Compare clears code().
        assert_eq!(r.step(abort, t).unwrap_err(), e);
        let mut p = to_compare(seq32(128));
        assert!(p.i.code().is_some());
        p.i.step(
            PairMsg::Abort {
                why: PairAbortReason::Mismatch,
            },
            p.t0,
        )
        .unwrap_err();
        assert_eq!(p.i.code(), None);
    }

    #[test]
    fn constructor_validation() {
        let mut rng = FixedNonces::new([seq32(0), seq32(1)]);
        // Equal fingerprints
        let e = SasInitiator::new(seq32(0), seq32(5), seq32(5), "a".into(), &mut rng).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        let e = SasResponder::new(seq32(0), seq32(5), seq32(5), "a".into(), &mut rng).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        // Reject 64-byte names and accept 63-byte names.
        let e =
            SasInitiator::new(seq32(0), seq32(5), seq32(6), "a".repeat(64), &mut rng).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        let e =
            SasResponder::new(seq32(0), seq32(5), seq32(6), "a".repeat(64), &mut rng).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        let (_, m) =
            SasInitiator::new(seq32(0), seq32(5), seq32(6), "a".repeat(63), &mut rng).unwrap();
        encode_pair(&m).unwrap();
        // Propagate RNG errors.
        let mut empty = FixedNonces::new([]);
        assert!(SasInitiator::new(seq32(0), seq32(5), seq32(6), "a".into(), &mut empty).is_err());
        assert!(SasResponder::new(seq32(0), seq32(5), seq32(6), "a".into(), &mut empty).is_err());
    }

    #[test]
    fn os_nonces_differ() {
        let mut o = OsNonces;
        let a = o.nonce().unwrap();
        let b = o.nonce().unwrap();
        assert_ne!(a, b);
        assert_ne!(a, [0; 32]);
    }

    #[test]
    fn debug_redacts_secrets() {
        let (i, _commit, r) = fresh(seq32(128));
        for s in [format!("{i:?}"), format!("{r:?}")] {
            assert!(!s.contains("nonce") && !s.contains("exporter") && !s.contains("fp_"));
        }
        let p = to_compare(seq32(128));
        let s = format!("{:?}", p.i);
        assert!(!s.contains("914556"));
    }

    #[test]
    fn all_outputs_fit_512() {
        // Both sides use multibyte names at the 63-byte limit.
        let name = "é".repeat(31); // 62 bytes
        let e = seq32(0);
        let mut check = |m: &PairMsg| {
            let b = encode_pair(m).unwrap();
            assert!(b.len() <= MAX_PAIR_MSG_BYTES);
        };
        let (mut i, commit) = SasInitiator::new(
            e,
            seq32(32),
            seq32(64),
            name.clone(),
            &mut FixedNonces::new([seq32(96)]),
        )
        .unwrap();
        check(&commit);
        let mut r = SasResponder::new(
            e,
            seq32(64),
            seq32(32),
            name,
            &mut FixedNonces::new([seq32(128)]),
        )
        .unwrap();
        let t = Instant::now();
        let mut flow: Vec<PairMsg> = r.step(commit, t).unwrap();
        flow.iter().for_each(&mut check);
        let reveal = i.step(flow.remove(0), t).unwrap();
        reveal.iter().for_each(&mut check);
        r.step(reveal[0].clone(), t).unwrap();
        for m in i
            .decide(true)
            .unwrap()
            .into_iter()
            .chain(r.decide(true).unwrap())
        {
            check(&m);
        }
        check(&PairMsg::Abort {
            why: PairAbortReason::Busy,
        });
    }
}
