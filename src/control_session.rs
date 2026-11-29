//! Mesin status lease tanpa I/O (`TargetLease`, `ControllerLease`, WS-12/D-05) dan
//! kendali sesi lama (`ControlTarget::run_authorized`, `run_controller`).
//!
//! Mesin baru hanya menerima frame/pesan + waktu (`Instant` disuntik pemanggil) dan
//! mengembalikan `Out { send: Vec<Outbound>, events: Vec<LeaseEvent> }`: `send` berisi
//! frame lease (`Outbound::Frame`) dan pesan (`Outbound::Msg`) dalam URUTAN KIRIM;
//! `events` memberi tahu pemilik (Granted, Ended, Denied, Expired, CloseConnection, ...).
//! Loop pemanggil: tunggu sampai `next_deadline()`, panggil `tick(now)`, kirim `send`.
//! Tidak ada soket, thread, tidur, atau `Instant::now()` di dalam mesin.
//!
//! Kode lama (`ControlTarget`, `run_authorized`, `run_controller`) dipertahankan sampai
//! WS-80; kode baru memakai `TargetLease`/`ControllerLease`.
//!
//! Receiver-side control for a locally authorized, mutually authenticated connection.
//! Run one target on a dedicated worker per desktop. Feed takeover, lock and
//! revocation into its stop channel. Native dispatch must return promptly.
//! The controller paces its heartbeat responses (e.g. one third of the lease).
use crate::lease::{Control, Input, Receiver, Session};
use crate::proto::{
    DenyReason, EndReason, FrameTag, InputKind, LeasePurpose, LeaseTiming, Message,
};
use crate::transport::{Channel, Connection};
use ring::rand::{SecureRandom, SystemRandom};
use std::collections::BTreeSet;
use std::io;
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

pub type SessionId = [u8; 16];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    Grant {
        id: SessionId,
    },
    Challenge {
        id: SessionId,
        nonce: [u8; 16],
    },
    Response {
        id: SessionId,
        nonce: [u8; 16],
    },
    Input {
        id: SessionId,
        seq: u64,
        event: Input,
    },
    End {
        id: SessionId,
    },
}

// Wire bytes come from `proto::{FrameTag, InputKind}` (two separate number spaces:
// frame tag 1-7, input payload kind 0-6).
const GRANT: u8 = FrameTag::Grant.as_u8();
const CHALLENGE: u8 = FrameTag::Challenge.as_u8();
const RESPONSE: u8 = FrameTag::Response.as_u8();
const INPUT: u8 = FrameTag::Input.as_u8();
const END: u8 = FrameTag::End.as_u8();
const KEY_DOWN: u8 = InputKind::KeyDown.as_u8();
const BUTTON_DOWN: u8 = InputKind::ButtonDown.as_u8();
const BUTTON_UP: u8 = InputKind::ButtonUp.as_u8();
const MOTION: u8 = InputKind::Motion.as_u8();
const SCROLL: u8 = InputKind::Scroll.as_u8();
const MOVE_TO: u8 = InputKind::MoveTo.as_u8();

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid control frame")
}

impl Frame {
    pub fn encode(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(34);
        let (tag, id) = match self {
            Self::Grant { id } => (GRANT, id),
            Self::Challenge { id, .. } => (CHALLENGE, id),
            Self::Response { id, .. } => (RESPONSE, id),
            Self::Input { id, .. } => (INPUT, id),
            Self::End { id } => (END, id),
        };
        bytes.push(tag);
        bytes.extend(id);
        match self {
            Self::Challenge { nonce, .. } | Self::Response { nonce, .. } => bytes.extend(nonce),
            Self::Input { seq, event, .. } => {
                bytes.extend(seq.to_be_bytes());
                match event {
                    Input::Down(control) | Input::Up(control) => {
                        let (tag, code) = match control {
                            Control::Key(code) => (KEY_DOWN, code),
                            Control::Button(code) => (BUTTON_DOWN, code),
                        };
                        bytes.push(tag + u8::from(matches!(event, Input::Up(_))));
                        bytes.extend(code.to_be_bytes());
                    }
                    Input::Motion { dx, dy } | Input::Scroll { dx, dy } => {
                        bytes.push(if matches!(event, Input::Motion { .. }) {
                            MOTION
                        } else {
                            SCROLL
                        });
                        bytes.extend(dx.to_be_bytes());
                        bytes.extend(dy.to_be_bytes());
                    }
                    Input::MoveTo { monitor, x, y } => {
                        bytes.push(MOVE_TO);
                        bytes.extend(monitor.to_be_bytes());
                        bytes.extend(x.to_be_bytes());
                        bytes.extend(y.to_be_bytes());
                    }
                }
            }
            _ => {}
        }
        bytes
    }

    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        let (tag, rest) = bytes.split_first().ok_or_else(invalid)?;
        let (id, tail) = rest.split_first_chunk::<16>().ok_or_else(invalid)?;
        let id = *id;
        Ok(match (*tag, tail) {
            (GRANT, []) => Self::Grant { id },
            (END, []) => Self::End { id },
            (CHALLENGE | RESPONSE, tail) => {
                let nonce = tail.try_into().map_err(|_| invalid())?;
                if *tag == CHALLENGE {
                    Self::Challenge { id, nonce }
                } else {
                    Self::Response { id, nonce }
                }
            }
            (INPUT, tail) => {
                let (seq, payload) = tail.split_first_chunk::<8>().ok_or_else(invalid)?;
                let seq = u64::from_be_bytes(*seq);
                let event = match *payload {
                    [kind @ KEY_DOWN..=BUTTON_UP, hi, lo] => {
                        let code = u16::from_be_bytes([hi, lo]);
                        let control = if kind < 2 {
                            Control::Key(code)
                        } else {
                            Control::Button(code)
                        };
                        if kind % 2 == 0 {
                            Input::Down(control)
                        } else {
                            Input::Up(control)
                        }
                    }
                    [kind @ MOTION..=SCROLL, a, b, c, d, e, f, g, h] => {
                        let dx = i32::from_be_bytes([a, b, c, d]);
                        let dy = i32::from_be_bytes([e, f, g, h]);
                        if kind == MOTION {
                            Input::Motion { dx, dy }
                        } else {
                            Input::Scroll { dx, dy }
                        }
                    }
                    [MOVE_TO, m0, m1, x0, x1, y0, y1] => Input::MoveTo {
                        monitor: u16::from_be_bytes([m0, m1]),
                        x: u16::from_be_bytes([x0, x1]),
                        y: u16::from_be_bytes([y0, y1]),
                    },
                    _ => return Err(invalid()),
                };
                Self::Input { id, seq, event }
            }
            _ => return Err(invalid()),
        })
    }
}

fn random_id() -> io::Result<SessionId> {
    let mut id = [0; 16];
    SystemRandom::new()
        .fill(&mut id)
        .map_err(|_| io::Error::other("secure randomness unavailable"))?;
    Ok(id)
}

pub struct ControlTarget {
    lease: Receiver,
    pending: BTreeSet<Control>,
}

impl ControlTarget {
    pub fn has_pending_releases(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn new(lifetime: Duration) -> Option<Self> {
        Some(Self {
            lease: Receiver::new(lifetime)?,
            pending: BTreeSet::new(),
        })
    }

    /// Failed releases stay owned by this target. Retry on the same desktop.
    pub fn retry_releases(
        &mut self,
        mut apply: impl FnMut(Input) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut failure = None;
        self.pending
            .retain(|control| match apply(Input::Up(*control)) {
                Ok(()) => false,
                Err(err) => {
                    failure = Some(err);
                    true
                }
            });
        failure.map_or(Ok(()), Err)
    }

    /// Dipertahankan sampai WS-80; kode baru memakai `TargetLease`.
    /// Call only after local approval of this connection's peer and direction.
    /// Dropping the stop sender or sending a unit requests local takeover.
    pub fn run_authorized(
        &mut self,
        mut connection: Connection,
        stop: mpsc::Receiver<()>,
        mut apply: impl FnMut(Input) -> io::Result<()>,
    ) -> io::Result<()> {
        if connection.channel() != Channel::Control {
            return Err(invalid());
        }
        self.retry_releases(&mut apply)?;
        if stop.try_recv() != Err(TryRecvError::Empty) {
            return Ok(());
        }
        let socket = connection.shutdown_handle()?;
        let id = random_id()?;
        let mut nonce = random_id()?;
        let now = Instant::now();
        let session = self
            .lease
            .grant(u64::from_be_bytes(id[..8].try_into().unwrap()), now)
            .ok_or_else(|| io::Error::other("cannot grant control lease"))?;
        if !self.lease.challenge(session, nonce, now) {
            self.pending.extend(self.lease.cancel(session));
            return Err(invalid());
        }
        let (incoming, frames) = mpsc::sync_channel(0);
        let (reply, outgoing) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().spawn(move || -> io::Result<()> {
            connection.write_frame(&Frame::Grant { id }.encode())?;
            connection.write_frame(&Frame::Challenge { id, nonce }.encode())?;
            loop {
                let frame = Frame::decode(&connection.read_frame()?)?;
                if incoming.send(frame).is_err() {
                    break;
                }
                match outgoing.recv() {
                    Ok(Some(frame)) => connection.write_frame(&Frame::encode(frame))?,
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
            Ok(())
        });
        let worker = match worker {
            Ok(worker) => worker,
            Err(error) => {
                self.pending.extend(self.lease.cancel(session));
                return Err(error);
            }
        };
        let mut network_ended = false;
        let result = (|| loop {
            if stop.try_recv() != Err(TryRecvError::Empty) {
                return Ok(());
            }
            let deadline = self.lease.deadline().unwrap();
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let frame = match frames.recv_timeout(remaining.min(Duration::from_millis(10))) {
                Ok(frame) => frame,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    network_ended = true;
                    return Ok(());
                }
            };
            if stop.try_recv() != Err(TryRecvError::Empty) {
                return Ok(());
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let response = match frame {
                Frame::Input {
                    id: peer,
                    seq,
                    event,
                } if peer == id => {
                    self.lease.input(session, seq, event, now, &mut apply)?;
                    None
                }
                Frame::Response {
                    id: peer,
                    nonce: received,
                } if peer == id => {
                    if !self.lease.renew(session, received, now) {
                        return Err(invalid());
                    }
                    nonce = random_id()?;
                    if !self.lease.challenge(session, nonce, now) {
                        return Err(invalid());
                    }
                    Some(Frame::Challenge { id, nonce })
                }
                Frame::End { id: peer } if peer == id => return Ok(()),
                _ => return Err(invalid()),
            };
            reply
                .send(response)
                .map_err(|_| io::ErrorKind::BrokenPipe)?;
        })();
        self.pending.extend(self.lease.cancel(session));
        let cleanup = self.retry_releases(apply);
        drop(reply);
        drop(frames);
        let _ = socket.shutdown();
        let network = worker
            .join()
            .map_err(|_| io::Error::other("control network worker panicked"))?;
        cleanup
            .and(result)
            .and(if network_ended { network } else { Ok(()) })
    }
}

/// Dipertahankan sampai WS-80; kode baru memakai `ControllerLease`.
/// Connect a local source (prefer a bounded sync_channel) to a granted session.
/// Dropping the input sender finishes queued events. For immediate takeover, send
/// to the separate stop channel (or drop its sender) and interrupt blocked
/// socket I/O via the connection shutdown handle. Set heartbeat below the lease.
pub fn run_controller(
    mut connection: Connection,
    local: mpsc::Receiver<Input>,
    stop: mpsc::Receiver<()>,
    heartbeat: Duration,
) -> io::Result<()> {
    if connection.channel() != Channel::Control || heartbeat.is_zero() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let Frame::Grant { id } = Frame::decode(&connection.read_frame()?)? else {
        return Err(invalid());
    };
    let cancelled = || stop.try_recv() != Err(TryRecvError::Empty);
    let mut seq = 0u64;
    loop {
        if cancelled() {
            return connection.write_frame(&Frame::End { id }.encode());
        }
        let Frame::Challenge { id: peer, nonce } = Frame::decode(&connection.read_frame()?)? else {
            return Err(invalid());
        };
        if peer != id {
            return Err(invalid());
        }
        let deadline = Instant::now()
            .checked_add(heartbeat)
            .ok_or(io::ErrorKind::InvalidInput)?;
        loop {
            if cancelled() {
                return connection.write_frame(&Frame::End { id }.encode());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match local.recv_timeout(remaining.min(Duration::from_millis(10))) {
                Ok(event) => {
                    if cancelled() {
                        return connection.write_frame(&Frame::End { id }.encode());
                    }
                    connection.write_frame(&Frame::Input { id, seq, event }.encode())?;
                    seq = seq
                        .checked_add(1)
                        .ok_or_else(|| io::Error::other("input sequence exhausted"))?;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return connection.write_frame(&Frame::End { id }.encode());
                }
                Err(RecvTimeoutError::Timeout) => continue,
            }
        }
        connection.write_frame(&Frame::Response { id, nonce }.encode())?;
    }
}

// ------------------------------------------------------------------------------------------
// Mesin status lease tanpa I/O (WS-12, D-05).

/// Penanda koneksi buram yang diberikan pemanggil (bukan dari kawat).
pub type ConnId = u64;

/// Satu keluaran berurutan dari mesin. Urutan dalam `Out::send` HARUS dipertahankan
/// pengirim (mis. `End` lama sebelum `LeaseRequest` baru).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outbound {
    /// Frame lease (tag 1-5, `Frame::encode`), prioritas tinggi.
    Frame(Frame),
    /// Pesan protokol (tag 6), prioritas menurut `Message::priority()`.
    Msg(Message),
}

/// Pemberitahuan untuk pemilik mesin (router/engine); bukan data kawat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseEvent {
    /// Tujuan: lease diberikan. Pengendali: `Grant` yang sah diterima.
    Granted { id: SessionId },
    /// Lease berakhir. Tujuan: alasan yang dipakai pada `LeaseEnded`. Pengendali: tujuan
    /// memberi tahu lewat `LeaseEnded`/`End`.
    Ended { id: SessionId, why: EndReason },
    /// Pengendali: permintaan ditolak tujuan.
    Denied { why: DenyReason },
    /// Pengendali: tenggat lokal habis. Router memperlakukannya sebagai akhir lease.
    Expired(ExpireCause),
    /// Pengendali: tutup koneksi dan dial ulang (permintaan lama tak terselesaikan
    /// dalam `STALE_CLOSE`, atau jam tak dapat dihitung).
    CloseConnection,
    /// Pengendali: `request` ditahan sampai permintaan lama (kedaluwarsa-tertunda) selesai.
    Held,
    /// Pengendali: `request` ditolak karena permintaan/lease masih berjalan.
    Busy,
    /// Tujuan: `apply` gagal (hasil tak pasti); lease diakhiri dengan `Error`.
    ApplyFailed(io::ErrorKind),
    /// Tujuan: pelepasan tuts gagal; tuts tetap milik mesin sampai `retry_releases` berhasil.
    ReleaseFailed(io::ErrorKind),
}

/// Tenggat pengendali yang habis (D-05 butir 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpireCause {
    /// `Grant` tidak tiba dalam tenggat grant sejak `LeaseRequest`.
    Grant,
    /// `Challenge` pertama tidak tiba dalam satu masa lease sejak `Grant`.
    FirstChallenge,
    /// `Challenge` berikutnya tidak tiba dalam satu masa lease sejak `Response` terakhir.
    Challenge,
}

/// Keluaran satu panggilan mesin: yang harus dikirim (berurutan) dan pemberitahuan.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Out {
    pub send: Vec<Outbound>,
    pub events: Vec<LeaseEvent>,
}

impl Out {
    pub fn is_empty(&self) -> bool {
        self.send.is_empty() && self.events.is_empty()
    }
    pub fn frames(&self) -> impl Iterator<Item = &Frame> {
        self.send.iter().filter_map(|o| match o {
            Outbound::Frame(f) => Some(f),
            Outbound::Msg(_) => None,
        })
    }
    pub fn msgs(&self) -> impl Iterator<Item = &Message> {
        self.send.iter().filter_map(|o| match o {
            Outbound::Msg(m) => Some(m),
            Outbound::Frame(_) => None,
        })
    }
    fn frame(&mut self, frame: Frame) {
        self.send.push(Outbound::Frame(frame));
    }
    fn msg(&mut self, msg: Message) {
        self.send.push(Outbound::Msg(msg));
    }
    fn event(&mut self, event: LeaseEvent) {
        self.events.push(event);
    }
}

/// Batas atas masa lease (D-05 butir 3).
pub const MAX_LEASE_LIFETIME: Duration = Duration::from_millis(1500);
/// Permintaan kedaluwarsa-tertunda yang tak terselesaikan sejak habis waktu selama ini
/// → `LeaseEvent::CloseConnection` (D-05 butir 4).
pub const STALE_CLOSE: Duration = Duration::from_millis(1500);

/// Valid bila masa 1..=1500 ms, heartbeat > 0 dan < masa, tenggat grant > 0.
fn valid_timing((lifetime, heartbeat, grant): LeaseTiming) -> bool {
    !lifetime.is_zero()
        && lifetime <= MAX_LEASE_LIFETIME
        && !heartbeat.is_zero()
        && heartbeat < lifetime
        && !grant.is_zero()
}

type Rng = Box<dyn FnMut() -> io::Result<[u8; 16]> + Send>;

#[derive(Clone, Copy)]
struct Current {
    id: SessionId,
    session: Session,
    conn: ConnId,
}

/// Sisi tujuan: mesin lease untuk SATU `Receiver` (satu lease aktif per tujuan).
/// Pemanggil menyuntikkan waktu monoton tak menurun dan `apply` (dispatch sinkron
/// ke `InputSink`); mesin tidak memakai soket, thread, tidur, atau `Instant::now()`.
///
/// Pilihan di luar kejelasan plan (didokumentasikan):
/// * `request` saat lease lain aktif (koneksi sama atau lain) atau saat masih ada tuts
///   yang belum terlepas: `LeaseDenied { Busy }`. Tidak ada pengambilalihan di sini;
///   pengambilalihan lokal dilakukan pemanggil lewat `end(Takeover, ..)` lalu `request`.
///   Pemanggil sebaiknya memanggil `tick`/`retry_releases` lebih dulu (mesin tidak punya
///   `apply` di `request`).
/// * Frame dengan id yang bukan id lease aktif (lama atau tak dikenal) diabaikan tanpa
///   efek. Frame bertipe salah (`Grant`/`Challenge` dari pengendali), `Response` dengan
///   nonce salah, atau `apply` gagal mengakhiri lease dengan `EndReason::Error`.
/// * `LeaseEnded` dikeluarkan SETELAH semua tuts milik sesi terlepas. Bila pelepasan
///   gagal, pengakuan ditunda sampai `retry_releases` berhasil.
pub struct TargetLease {
    lease: Receiver,
    pending: BTreeSet<Control>,
    cur: Option<Current>,
    owed: Option<(SessionId, EndReason)>,
    rng: Rng,
}

impl TargetLease {
    /// `None` bila `timing` tak sah (masa 0 atau > 1500 ms, heartbeat tak < masa, ...).
    pub fn new(timing: LeaseTiming) -> Option<Self> {
        Self::with_rng(timing, Box::new(random_id))
    }

    /// Seperti `new` dengan sumber acak (id sesi, nonce) yang disuntik, untuk tes.
    pub fn with_rng(timing: LeaseTiming, rng: Rng) -> Option<Self> {
        valid_timing(timing).then_some(())?;
        Some(Self {
            lease: Receiver::new(timing.0)?,
            pending: BTreeSet::new(),
            cur: None,
            owed: None,
            rng,
        })
    }

    pub fn has_pending_releases(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Koneksi pemilik lease aktif.
    pub fn active_conn(&self) -> Option<ConnId> {
        self.cur.map(|c| c.conn)
    }

    pub fn active_id(&self) -> Option<SessionId> {
        self.cur.map(|c| c.id)
    }

    /// Tenggat berikutnya yang perlu `tick` (kedaluwarsa lease aktif).
    pub fn next_deadline(&self) -> Option<Instant> {
        self.lease.deadline()
    }

    /// Panggil hanya setelah persetujuan lokal peer dan arah koneksi `conn`.
    pub fn request(&mut self, conn: ConnId, now: Instant) -> Out {
        let mut out = Out::default();
        if self.cur.is_some() || !self.pending.is_empty() {
            return Self::deny(out, DenyReason::Busy);
        }
        let (Ok(id), Ok(nonce)) = ((self.rng)(), (self.rng)()) else {
            return Self::deny(out, DenyReason::Unsupported);
        };
        let Some(session) = self.lease.grant(conn, now) else {
            return Self::deny(out, DenyReason::Busy);
        };
        if !self.lease.challenge(session, nonce, now) {
            self.pending.extend(self.lease.cancel(session));
            return Self::deny(out, DenyReason::Unsupported);
        }
        self.cur = Some(Current { id, session, conn });
        out.frame(Frame::Grant { id });
        out.frame(Frame::Challenge { id, nonce });
        out.event(LeaseEvent::Granted { id });
        out
    }

    fn deny(mut out: Out, why: DenyReason) -> Out {
        out.msg(Message::LeaseDenied { why });
        out
    }

    /// Proses satu frame lease dari pengendali (koneksi pemilik lease; pemanggil
    /// memilah menurut `active_conn`).
    pub fn on_frame(
        &mut self,
        frame: Frame,
        now: Instant,
        mut apply: impl FnMut(Input) -> io::Result<()>,
    ) -> Out {
        let mut out = Out::default();
        self.expire(now, &mut apply, &mut out);
        let Some(cur) = self.cur else { return out };
        let id = match frame {
            Frame::Grant { id }
            | Frame::Challenge { id, .. }
            | Frame::Response { id, .. }
            | Frame::Input { id, .. }
            | Frame::End { id } => id,
        };
        if id != cur.id {
            return out;
        }
        match frame {
            Frame::Input { seq, event, .. } => {
                if let Err(err) = self.lease.input(cur.session, seq, event, now, &mut apply) {
                    out.event(LeaseEvent::ApplyFailed(err.kind()));
                    self.finish(EndReason::Error, &mut apply, &mut out);
                }
            }
            Frame::Response { nonce, .. } => {
                let next = (self.rng)();
                match next {
                    Ok(next) if self.lease.renew(cur.session, nonce, now) => {
                        if self.lease.challenge(cur.session, next, now) {
                            out.frame(Frame::Challenge { id, nonce: next });
                        } else {
                            self.finish(EndReason::Error, &mut apply, &mut out);
                        }
                    }
                    _ => self.finish(EndReason::Error, &mut apply, &mut out),
                }
            }
            Frame::End { .. } => self.finish(EndReason::Released, &mut apply, &mut out),
            Frame::Grant { .. } | Frame::Challenge { .. } => {
                self.finish(EndReason::Error, &mut apply, &mut out)
            }
        }
        out
    }

    /// Kedaluwarsa lease aktif pada/ setelah tenggatnya (tanpa lalu lintas pun).
    pub fn tick(&mut self, now: Instant, mut apply: impl FnMut(Input) -> io::Result<()>) -> Out {
        let mut out = Out::default();
        self.expire(now, &mut apply, &mut out);
        out
    }

    /// Akhiri lease aktif oleh tujuan sendiri (takeover, Locked, Sleep, Revoked,
    /// MonitorsChanged, Error, ...). Tidak ada lease: keluaran kosong.
    pub fn end(&mut self, why: EndReason, mut apply: impl FnMut(Input) -> io::Result<()>) -> Out {
        let mut out = Out::default();
        self.finish(why, &mut apply, &mut out);
        out
    }

    /// Seperti `end` tetapi hanya bila lease aktif milik `conn` (koneksi putus/ditutup).
    pub fn end_conn(
        &mut self,
        conn: ConnId,
        why: EndReason,
        apply: impl FnMut(Input) -> io::Result<()>,
    ) -> Out {
        if self.active_conn() == Some(conn) {
            self.end(why, apply)
        } else {
            Out::default()
        }
    }

    /// Pelepasan gagal tetap milik mesin ini; ulangi di desktop yang sama. Sukses
    /// melepas semua dan mengeluarkan `LeaseEnded` yang tertunda (bila ada).
    pub fn retry_releases(
        &mut self,
        mut apply: impl FnMut(Input) -> io::Result<()>,
    ) -> io::Result<Out> {
        let mut out = Out::default();
        self.release(&mut apply, &mut out)?;
        Ok(out)
    }

    fn expire(
        &mut self,
        now: Instant,
        apply: &mut dyn FnMut(Input) -> io::Result<()>,
        out: &mut Out,
    ) {
        if self.cur.is_some() && self.lease.deadline().is_some_and(|d| now >= d) {
            self.finish(EndReason::Expired, apply, out);
        }
    }

    fn finish(
        &mut self,
        why: EndReason,
        apply: &mut dyn FnMut(Input) -> io::Result<()>,
        out: &mut Out,
    ) {
        let Some(cur) = self.cur.take() else { return };
        self.pending.extend(self.lease.cancel(cur.session));
        self.owed = Some((cur.id, why));
        out.event(LeaseEvent::Ended { id: cur.id, why });
        let _ = self.release(apply, out);
    }

    /// Lepas semua tuts tertunda; bila tuntas, keluarkan `LeaseEnded` yang terutang.
    fn release(
        &mut self,
        apply: &mut dyn FnMut(Input) -> io::Result<()>,
        out: &mut Out,
    ) -> io::Result<()> {
        let mut failure = None;
        self.pending
            .retain(|control| match apply(Input::Up(*control)) {
                Ok(()) => false,
                Err(err) => {
                    failure = Some(err);
                    true
                }
            });
        if let Some(err) = failure {
            out.event(LeaseEvent::ReleaseFailed(err.kind()));
            return Err(err);
        }
        if let Some((id, why)) = self.owed.take() {
            out.msg(Message::LeaseEnded { id, why });
        }
        Ok(())
    }
}

struct Active {
    id: SessionId,
    /// `Response` terjadwal: (nonce, waktu kirim).
    due: Option<([u8; 16], Instant)>,
    /// Tenggat `Challenge` berikutnya; berlaku hanya bila tak ada `due`.
    challenge_by: Instant,
    /// Waktu `Response` terakhir dikirim (`None` sebelum yang pertama).
    last_response: Option<Instant>,
    first: bool,
    next_seq: Option<u64>,
}

enum CState {
    Idle,
    Requested {
        deadline: Instant,
    },
    /// Permintaan habis waktu/ditinggalkan, jawabannya belum datang.
    Stale {
        close_at: Instant,
    },
    Active(Active),
    Closed,
}

/// Sisi pengendali: SATU instance per koneksi kendali (satu permintaan tertunda per
/// koneksi, D-05 butir 4). Loop pemanggil: `tick(now)` pada `next_deadline()`, kirim
/// isi `Out::send` berurutan, tangani `Out::events`.
///
/// Nomor urut input: satu lease HANYA memakai SATU sumber seq. Produksi: `MuxHandle::send_input`
/// (mux yang memberi `seq`) dan `input_frame` TIDAK dipakai. Jalur tanpa mux/tes: `input_frame`
/// memberi seq monoton mulai 0.
pub struct ControllerLease {
    heartbeat: Duration,
    lifetime: Duration,
    grant_timeout: Duration,
    state: CState,
    queued: Option<LeasePurpose>,
}

impl ControllerLease {
    /// `None` bila `timing` tak sah (lihat `TargetLease::new`).
    pub fn new(timing: LeaseTiming) -> Option<Self> {
        valid_timing(timing).then_some(Self {
            lifetime: timing.0,
            heartbeat: timing.1,
            grant_timeout: timing.2,
            state: CState::Idle,
            queued: None,
        })
    }

    pub fn is_active(&self) -> bool {
        matches!(self.state, CState::Active(_))
    }

    pub fn active_id(&self) -> Option<SessionId> {
        match &self.state {
            CState::Active(a) => Some(a.id),
            _ => None,
        }
    }

    /// Ada `LeaseRequest` yang belum terjawab (termasuk kedaluwarsa-tertunda).
    pub fn is_pending(&self) -> bool {
        matches!(self.state, CState::Requested { .. } | CState::Stale { .. })
    }

    /// Koneksi harus ditutup (permintaan lama tak terselesaikan); mesin tak dapat dipakai lagi.
    pub fn is_closed(&self) -> bool {
        matches!(self.state, CState::Closed)
    }

    /// Minta lease. Idle: kirim `LeaseRequest`. Kedaluwarsa-tertunda: ditahan (`Held`) dan
    /// dikirim otomatis begitu yang lama terselesaikan. Requested/Active: `Busy`
    /// (akhiri lebih dulu dengan `end`).
    pub fn request(&mut self, now: Instant, purpose: LeasePurpose) -> Out {
        let mut out = Out::default();
        self.request_into(now, purpose, &mut out);
        out
    }

    fn request_into(&mut self, now: Instant, purpose: LeasePurpose, out: &mut Out) {
        match self.state {
            CState::Idle => match now.checked_add(self.grant_timeout) {
                Some(deadline) => {
                    self.state = CState::Requested { deadline };
                    out.msg(Message::LeaseRequest { purpose });
                }
                None => {
                    self.state = CState::Closed;
                    out.event(LeaseEvent::CloseConnection);
                }
            },
            CState::Stale { .. } => {
                self.queued = Some(purpose);
                out.event(LeaseEvent::Held);
            }
            CState::Requested { .. } | CState::Active(_) => out.event(LeaseEvent::Busy),
            CState::Closed => out.event(LeaseEvent::CloseConnection),
        }
    }

    /// Permintaan tertunda selesai: kirim yang ditahan (bila ada).
    fn resolved(&mut self, now: Instant, out: &mut Out) {
        self.state = CState::Idle;
        if let Some(purpose) = self.queued.take() {
            self.request_into(now, purpose, out);
        }
    }

    pub fn on_frame(&mut self, frame: Frame, now: Instant) -> Out {
        let mut out = Out::default();
        self.tick_into(now, &mut out);
        match frame {
            Frame::Grant { id } => match &self.state {
                CState::Requested { .. } => {
                    let Some(challenge_by) = now.checked_add(self.lifetime) else {
                        out.frame(Frame::End { id });
                        self.state = CState::Idle;
                        return out;
                    };
                    self.state = CState::Active(Active {
                        id,
                        due: None,
                        challenge_by,
                        last_response: None,
                        first: true,
                        next_seq: Some(0),
                    });
                    out.event(LeaseEvent::Granted { id });
                }
                CState::Stale { .. } => {
                    // Jawaban terlambat: akhiri, tidak pernah "granted".
                    out.frame(Frame::End { id });
                    self.resolved(now, &mut out);
                }
                CState::Active(a) if a.id == id => {}
                _ => out.frame(Frame::End { id }),
            },
            Frame::Challenge { id, nonce } => {
                if let CState::Active(a) = &mut self.state {
                    if a.id == id {
                        // Jeda heartbeat dihitung sejak Response TERAKHIR, bukan sejak
                        // Challenge tiba: satu siklus = max(heartbeat, RTT). Dengan
                        // "tiba + heartbeat" siklus = RTT + heartbeat, padahal
                        // `lease::Receiver` butuh dua siklus dalam satu masa lease, sehingga
                        // rute lambat yang sarat (RTT > 350 ms) selalu kedaluwarsa.
                        // Response pertama segera.
                        let at = match a.last_response {
                            None => Some(now),
                            Some(last) => last.checked_add(self.heartbeat).map(|t| t.max(now)),
                        };
                        if let Some(at) = at {
                            a.due = Some((nonce, at));
                            a.first = false;
                        }
                    }
                }
            }
            Frame::End { id } => {
                if self.active_id() == Some(id) {
                    self.state = CState::Idle;
                    out.event(LeaseEvent::Ended {
                        id,
                        why: EndReason::Released,
                    });
                }
            }
            Frame::Response { .. } | Frame::Input { .. } => {}
        }
        out
    }

    /// Pesan dari tujuan: `LeaseDenied` dan `LeaseEnded`; lainnya diabaikan.
    pub fn on_message(&mut self, msg: &Message, now: Instant) -> Out {
        let mut out = Out::default();
        self.tick_into(now, &mut out);
        match (msg, &self.state) {
            (Message::LeaseDenied { why }, CState::Requested { .. }) => {
                out.event(LeaseEvent::Denied { why: *why });
                self.resolved(now, &mut out);
            }
            (Message::LeaseDenied { .. }, CState::Stale { .. }) => self.resolved(now, &mut out),
            (Message::LeaseEnded { id, why }, CState::Active(a)) if a.id == *id => {
                out.event(LeaseEvent::Ended { id: *id, why: *why });
                self.state = CState::Idle;
            }
            _ => {}
        }
        out
    }

    /// Hasilkan `Response` yang jatuh tempo dan nyatakan `Expired`/`CloseConnection`.
    pub fn tick(&mut self, now: Instant) -> Out {
        let mut out = Out::default();
        self.tick_into(now, &mut out);
        out
    }

    fn tick_into(&mut self, now: Instant, out: &mut Out) {
        match &mut self.state {
            CState::Requested { deadline } if now >= *deadline => {
                let close_at = deadline.checked_add(STALE_CLOSE);
                self.state = close_at.map_or(CState::Closed, |close_at| CState::Stale { close_at });
                out.event(LeaseEvent::Expired(ExpireCause::Grant));
            }
            CState::Active(a) => {
                if let Some((nonce, at)) = a.due {
                    if now >= at {
                        a.due = None;
                        a.last_response = Some(now);
                        out.frame(Frame::Response { id: a.id, nonce });
                        // Satu masa sejak Response BENAR-BENAR dikirim (D-05 butir 1), bukan
                        // sejak jadwalnya: `tick` yang terlambat tidak memperpendek tenggat.
                        a.challenge_by = now.checked_add(self.lifetime).unwrap_or(now);
                    }
                } else if now >= a.challenge_by {
                    let cause = if a.first {
                        ExpireCause::FirstChallenge
                    } else {
                        ExpireCause::Challenge
                    };
                    let id = a.id;
                    self.state = CState::Idle;
                    // Beri tahu tujuan secepatnya (upaya terbaik; tujuan punya tenggat sendiri).
                    out.frame(Frame::End { id });
                    out.event(LeaseEvent::Expired(cause));
                    return;
                }
            }
            _ => {}
        }
        if let CState::Stale { close_at } = self.state {
            if now >= close_at {
                self.state = CState::Closed;
                self.queued = None;
                out.event(LeaseEvent::CloseConnection);
            }
        }
    }

    /// Tenggat berikutnya yang perlu `tick`.
    pub fn next_deadline(&self) -> Option<Instant> {
        match &self.state {
            CState::Requested { deadline } => Some(*deadline),
            CState::Stale { close_at } => Some(*close_at),
            CState::Active(a) => Some(a.due.map_or(a.challenge_by, |(_, at)| at)),
            CState::Idle | CState::Closed => None,
        }
    }

    /// Akhiri dari sisi pengendali. Active: kirim `End`. Requested: permintaan
    /// ditinggalkan (menjadi kedaluwarsa-tertunda sejak `now`; jawabannya akan dijawab `End`
    /// bila `Grant`). Lainnya: tidak ada efek.
    pub fn end(&mut self, now: Instant) -> Out {
        let mut out = Out::default();
        match &self.state {
            CState::Active(a) => {
                out.frame(Frame::End { id: a.id });
                self.state = CState::Idle;
            }
            CState::Requested { .. } => {
                self.state = now
                    .checked_add(STALE_CLOSE)
                    .map_or(CState::Closed, |close_at| CState::Stale { close_at });
            }
            _ => {}
        }
        out
    }

    /// Frame input ber-seq untuk jalur tanpa mux/tes (lihat peringatan satu sumber seq).
    /// `None` bila tak ada lease aktif atau seq habis.
    pub fn input_frame(&mut self, event: Input) -> Option<Frame> {
        let CState::Active(a) = &mut self.state else {
            return None;
        };
        let seq = a.next_seq?;
        a.next_seq = seq.checked_add(1);
        Some(Frame::Input {
            id: a.id,
            seq,
            event,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::Credentials;
    use rcgen::{generate_simple_self_signed, CertifiedKey, KeyPair};
    use rustls::pki_types::{PrivatePkcs8KeyDer, ServerName};
    use std::net::{TcpListener, TcpStream};

    const KEY: Control = Control::Key(4);
    const TIMEOUT: Duration = Duration::from_secs(5);

    fn pair() -> (Connection, Connection) {
        fn credentials(a: &CertifiedKey<KeyPair>, b: &CertifiedKey<KeyPair>) -> Credentials {
            Credentials {
                certificate: a.cert.der().clone(),
                key: PrivatePkcs8KeyDer::from(a.signing_key.serialize_der()).into(),
                peer: b.cert.der().clone(),
            }
        }
        let a = generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let b = generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let (client, server) = (credentials(&a, &b), credentials(&b, &a));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let target = thread::spawn(move || {
            server
                .accept(listener.accept().unwrap().0, TIMEOUT)
                .unwrap()
        });
        let source = client
            .connect(
                TcpStream::connect(address).unwrap(),
                ServerName::try_from("localhost").unwrap(),
                Channel::Control,
                TIMEOUT,
            )
            .unwrap();
        (source, target.join().unwrap())
    }

    fn grant(client: &mut Connection) -> (SessionId, [u8; 16]) {
        let Frame::Grant { id } = Frame::decode(&client.read_frame().unwrap()).unwrap() else {
            panic!()
        };
        let Frame::Challenge { id: peer, nonce } =
            Frame::decode(&client.read_frame().unwrap()).unwrap()
        else {
            panic!()
        };
        assert_eq!(peer, id);
        (id, nonce)
    }

    #[test]
    fn exact_wire_forms() {
        let id = [9; 16];
        let mut frames = vec![
            Frame::Grant { id },
            Frame::End { id },
            Frame::Challenge { id, nonce: id },
            Frame::Response { id, nonce: id },
        ];
        for event in [
            Input::Down(KEY),
            Input::Up(KEY),
            Input::Down(Control::Button(7)),
            Input::Up(Control::Button(7)),
            Input::Motion {
                dx: i32::MIN,
                dy: i32::MAX,
            },
            Input::Scroll { dx: 1, dy: -1 },
            Input::MoveTo {
                monitor: 0x0102,
                x: 0x0304,
                y: 0xfffe,
            },
        ] {
            frames.push(Frame::Input {
                id,
                seq: u64::MAX,
                event,
            });
        }
        for frame in frames {
            let mut bytes = frame.encode();
            assert_eq!(Frame::decode(&bytes).unwrap(), frame);
            for end in 0..bytes.len() {
                assert!(Frame::decode(&bytes[..end]).is_err());
            }
            bytes.push(0);
            assert!(Frame::decode(&bytes).is_err());
        }
    }

    #[test]
    fn move_to_exact_bytes_and_malformed_payloads() {
        let id = [9; 16];
        let frame = Frame::Input {
            id,
            seq: 0x0102_0304_0506_0708,
            event: Input::MoveTo {
                monitor: 0x0102,
                x: 0x0304,
                y: 0xfffe,
            },
        };
        let mut expected = vec![4];
        expected.extend(id);
        expected.extend([1, 2, 3, 4, 5, 6, 7, 8]);
        expected.extend([6, 1, 2, 3, 4, 0xff, 0xfe]);
        assert_eq!(frame.encode(), expected);
        assert_eq!(Frame::decode(&expected).unwrap(), frame);
        // Truncated payload (every length short of full) and trailing byte.
        for cut in 1..=6 {
            assert!(Frame::decode(&expected[..expected.len() - cut]).is_err());
        }
        expected.push(0);
        assert!(Frame::decode(&expected).is_err());
        // Broadcast sentinel survives a round trip.
        let broadcast = Frame::Input {
            id,
            seq: 1,
            event: Input::MoveTo {
                monitor: 0xFFFF,
                x: 0,
                y: 65535,
            },
        };
        assert_eq!(Frame::decode(&broadcast.encode()).unwrap(), broadcast);
        // Frame tags 6 and 7 are reserved for other modules.
        for tag in [FrameTag::Msg.as_u8(), FrameTag::Part.as_u8()] {
            let mut bytes = vec![tag];
            bytes.extend(id);
            assert!(Frame::decode(&bytes).is_err());
        }
    }

    #[test]
    fn heartbeat_replay_input_replay_and_pending_cleanup() {
        let (mut client, server) = pair();
        let (_hold, stop) = mpsc::channel();
        let task = thread::spawn(move || {
            let mut target = ControlTarget::new(TIMEOUT).unwrap();
            let mut applied = Vec::new();
            let result = target.run_authorized(server, stop, |event| {
                applied.push(event);
                if event == Input::Up(KEY) {
                    return Err(io::Error::other("uncertain release"));
                }
                Ok(())
            });
            assert_eq!(result.unwrap_err().to_string(), "uncertain release");
            target
                .retry_releases(|event| {
                    applied.push(event);
                    Ok(())
                })
                .unwrap();
            assert_eq!(applied, [Input::Down(KEY), Input::Up(KEY), Input::Up(KEY)]);
        });
        let (id, nonce) = grant(&mut client);
        for event in [Input::Down(KEY), Input::Up(KEY)] {
            client
                .write_frame(&Frame::Input { id, seq: 1, event }.encode())
                .unwrap();
        }
        let response = Frame::Response { id, nonce }.encode();
        client.write_frame(&response).unwrap();
        let Frame::Challenge { nonce: next, .. } =
            Frame::decode(&client.read_frame().unwrap()).unwrap()
        else {
            panic!()
        };
        assert_ne!(next, nonce);
        client.write_frame(&response).unwrap();
        task.join().unwrap();
    }

    #[test]
    fn idle_deadline_or_takeover_releases_with_open_socket() {
        for takeover in [false, true] {
            let (mut client, server) = pair();
            let (signal, stop) = mpsc::channel();
            let (applied, events) = mpsc::channel();
            let ttl = if takeover {
                TIMEOUT
            } else {
                Duration::from_millis(250)
            };
            let task = thread::spawn(move || {
                ControlTarget::new(ttl)
                    .unwrap()
                    .run_authorized(server, stop, |event| {
                        applied.send(event).unwrap();
                        Ok(())
                    })
            });
            let (id, _) = grant(&mut client);
            client
                .write_frame(
                    &Frame::Input {
                        id,
                        seq: 0,
                        event: Input::Down(KEY),
                    }
                    .encode(),
                )
                .unwrap();
            assert_eq!(events.recv_timeout(TIMEOUT).unwrap(), Input::Down(KEY));
            if takeover {
                signal.send(()).unwrap();
            }
            assert_eq!(
                events.recv_timeout(Duration::from_secs(2)).unwrap(),
                Input::Up(KEY)
            );
            let result = task.join().unwrap();
            if takeover {
                result.unwrap();
            } else {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
            }
        }
    }

    #[test]
    fn controller_end_cleans_up_and_malformed_or_disconnect_fails() {
        for mode in 0..4 {
            let (mut client, server) = pair();
            let (_hold, stop) = mpsc::channel();
            let task = thread::spawn(move || {
                let mut events = Vec::new();
                let result =
                    ControlTarget::new(TIMEOUT)
                        .unwrap()
                        .run_authorized(server, stop, |event| {
                            events.push(event);
                            Ok(())
                        });
                (result, events)
            });
            if mode == 0 || mode == 3 {
                let (send, local) = mpsc::sync_channel(1);
                send.send(Input::Down(KEY)).unwrap();
                drop(send);
                let (cancel, signal) = mpsc::channel();
                if mode == 3 {
                    cancel.send(()).unwrap();
                }
                run_controller(client, local, signal, Duration::from_millis(30)).unwrap();
            } else {
                let (id, _) = grant(&mut client);
                client
                    .write_frame(
                        &Frame::Input {
                            id,
                            seq: 0,
                            event: Input::Down(KEY),
                        }
                        .encode(),
                    )
                    .unwrap();
                if mode == 1 {
                    client.write_frame(&[0xff]).unwrap();
                }
                drop(client);
            }
            let (result, events) = task.join().unwrap();
            if mode == 3 {
                assert!(events.is_empty());
                result.unwrap();
                continue;
            }
            assert_eq!(events, [Input::Down(KEY), Input::Up(KEY)]);
            if mode == 0 {
                result.unwrap();
            } else {
                assert!(result.is_err());
            }
        }
    }
}

#[cfg(test)]
mod lease_engine_tests {
    use super::*;
    use crate::proto::{LEASE_FAST_DEFAULT, LEASE_SLOW_DEFAULT};

    const KEY: Control = Control::Key(4);
    const FOCUS: LeasePurpose = LeasePurpose::Focus;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn counter_rng() -> Rng {
        let mut n = 0u8;
        Box::new(move || {
            n = n.wrapping_add(1);
            Ok([n; 16])
        })
    }

    fn target() -> TargetLease {
        TargetLease::with_rng((ms(750), ms(200), ms(500)), counter_rng()).unwrap()
    }

    fn controller() -> ControllerLease {
        ControllerLease::new((ms(750), ms(200), ms(500))).unwrap()
    }

    fn ok(_: Input) -> io::Result<()> {
        Ok(())
    }

    /// Ambil (id, nonce) dari keluaran `request` tujuan.
    fn granted(out: &Out) -> (SessionId, [u8; 16]) {
        let frames: Vec<_> = out.frames().copied().collect();
        let [Frame::Grant { id }, Frame::Challenge { id: id2, nonce }] = frames[..] else {
            panic!("expected Grant+Challenge, got {out:?}")
        };
        assert_eq!(id, id2);
        (id, nonce)
    }

    fn only_msg(out: &Out) -> Message {
        let msgs: Vec<_> = out.msgs().cloned().collect();
        assert_eq!(msgs.len(), 1, "{out:?}");
        msgs[0].clone()
    }

    #[test]
    fn timing_validation() {
        assert!(TargetLease::new(LEASE_FAST_DEFAULT).is_some());
        assert!(TargetLease::new(LEASE_SLOW_DEFAULT).is_some());
        assert!(ControllerLease::new(LEASE_SLOW_DEFAULT).is_some());
        for bad in [
            (ms(0), ms(1), ms(1)),
            (ms(1501), ms(200), ms(500)),
            (ms(750), ms(0), ms(500)),
            (ms(750), ms(750), ms(500)),
            (ms(750), ms(200), ms(0)),
        ] {
            assert!(TargetLease::new(bad).is_none(), "{bad:?}");
            assert!(ControllerLease::new(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn heartbeat_replay_input_replay_and_pending_cleanup() {
        let t0 = Instant::now();
        let mut target = target();
        let out = target.request(1, t0);
        let (id, _) = granted(&out);
        let mut applied = Vec::new();
        for (seq, event) in [(1, Input::Down(KEY)), (2, Input::Up(KEY))] {
            let out = target.on_frame(Frame::Input { id, seq, event }, t0, |event| {
                applied.push(event);
                if event == Input::Up(KEY) {
                    return Err(io::Error::other("uncertain release"));
                }
                Ok(())
            });
            if event == Input::Up(KEY) {
                assert_eq!(out.events[0], LeaseEvent::ApplyFailed(io::ErrorKind::Other));
            }
        }
        // Up gagal: lease berakhir Error, tuts tetap milik mesin, belum ada LeaseEnded.
        assert!(target.has_pending_releases());
        assert!(target.active_id().is_none());
        let mut retried = Vec::new();
        let out = target
            .retry_releases(|e| {
                retried.push(e);
                Ok(())
            })
            .unwrap();
        assert_eq!(retried, [Input::Up(KEY)]);
        assert_eq!(
            only_msg(&out),
            Message::LeaseEnded {
                id,
                why: EndReason::Error
            }
        );
        assert!(!target.has_pending_releases());
        // Seperti tes lama: Down, Up (gagal), Up (pelepasan langsung, gagal lagi); Up ulang di atas.
        assert_eq!(applied, [Input::Down(KEY), Input::Up(KEY), Input::Up(KEY)]);
    }

    #[test]
    fn challenge_response_cycle_and_replayed_response_ends_lease() {
        let t0 = Instant::now();
        let mut target = target();
        let (id, nonce) = granted(&target.request(1, t0));
        let out = target.on_frame(Frame::Response { id, nonce }, t0 + ms(200), ok);
        let [Frame::Challenge { nonce: next, .. }] = out.frames().copied().collect::<Vec<_>>()[..]
        else {
            panic!("{out:?}")
        };
        assert_ne!(next, nonce);
        // Response memperpanjang masa lease sampai tenggat Challenge (200 + 750 ms).
        assert_eq!(target.next_deadline(), Some(t0 + ms(750)));
        // Response yang sama diulang: nonce lama -> Error.
        let out = target.on_frame(Frame::Response { id, nonce }, t0 + ms(300), ok);
        assert!(out.events.contains(&LeaseEvent::Ended {
            id,
            why: EndReason::Error
        }));
        assert_eq!(
            only_msg(&out),
            Message::LeaseEnded {
                id,
                why: EndReason::Error
            }
        );
    }

    #[test]
    fn idle_deadline_releases_exactly_at_deadline_with_connection_open() {
        let t0 = Instant::now();
        let mut target = target();
        let (id, _) = granted(&target.request(1, t0));
        let mut applied = Vec::new();
        target.on_frame(
            Frame::Input {
                id,
                seq: 0,
                event: Input::Down(KEY),
            },
            t0,
            |e| {
                applied.push(e);
                Ok(())
            },
        );
        assert_eq!(target.next_deadline(), Some(t0 + ms(750)));
        assert!(target.tick(t0 + ms(749), ok).is_empty());
        let out = target.tick(t0 + ms(750), |e| {
            applied.push(e);
            Ok(())
        });
        assert_eq!(
            only_msg(&out),
            Message::LeaseEnded {
                id,
                why: EndReason::Expired
            }
        );
        assert_eq!(applied, [Input::Down(KEY), Input::Up(KEY)]);
        assert!(target.active_id().is_none());
        // Frame lama setelah kedaluwarsa diabaikan.
        assert!(target
            .on_frame(Frame::End { id }, t0 + ms(800), ok)
            .is_empty());
    }

    #[test]
    fn local_takeover_releases_and_reports() {
        let t0 = Instant::now();
        let mut target = target();
        let (id, _) = granted(&target.request(1, t0));
        let mut applied = Vec::new();
        let mut apply = |e: Input| {
            applied.push(e);
            Ok(())
        };
        target.on_frame(
            Frame::Input {
                id,
                seq: 0,
                event: Input::Down(KEY),
            },
            t0,
            &mut apply,
        );
        let out = target.end(EndReason::Takeover, &mut apply);
        assert_eq!(
            only_msg(&out),
            Message::LeaseEnded {
                id,
                why: EndReason::Takeover
            }
        );
        assert_eq!(applied, [Input::Down(KEY), Input::Up(KEY)]);
        assert!(target.end(EndReason::Takeover, ok).is_empty());
    }

    #[test]
    fn controller_end_releases_then_acks_released_and_malformed_ends_error() {
        let t0 = Instant::now();
        for mode in 0..2 {
            let mut target = target();
            let (id, _) = granted(&target.request(1, t0));
            let mut events = Vec::new();
            let mut apply = |e: Input| {
                events.push(e);
                Ok(())
            };
            target.on_frame(
                Frame::Input {
                    id,
                    seq: 0,
                    event: Input::Down(KEY),
                },
                t0,
                &mut apply,
            );
            let (frame, why) = if mode == 0 {
                (Frame::End { id }, EndReason::Released)
            } else {
                (Frame::Grant { id }, EndReason::Error)
            };
            let out = target.on_frame(frame, t0 + ms(1), &mut apply);
            assert_eq!(only_msg(&out), Message::LeaseEnded { id, why });
            assert_eq!(events, [Input::Down(KEY), Input::Up(KEY)]);
        }
    }

    #[test]
    fn second_lease_on_same_connection_after_end() {
        let t0 = Instant::now();
        let mut target = target();
        let (id1, _) = granted(&target.request(7, t0));
        let out = target.on_frame(Frame::End { id: id1 }, t0, ok);
        assert_eq!(
            only_msg(&out),
            Message::LeaseEnded {
                id: id1,
                why: EndReason::Released
            }
        );
        let (id2, _) = granted(&target.request(7, t0 + ms(10)));
        assert_ne!(id1, id2);
        assert_eq!(target.active_conn(), Some(7));
        // Frame untuk id lama tidak berpengaruh pada lease kedua.
        let mut applied = Vec::new();
        let out = target.on_frame(
            Frame::Input {
                id: id1,
                seq: 0,
                event: Input::Down(KEY),
            },
            t0 + ms(11),
            |e| {
                applied.push(e);
                Ok(())
            },
        );
        assert!(out.is_empty() && applied.is_empty());
        assert_eq!(target.active_id(), Some(id2));
    }

    #[test]
    fn request_while_another_lease_active_is_denied_busy() {
        let t0 = Instant::now();
        let mut target = target();
        let (id, _) = granted(&target.request(1, t0));
        for conn in [1, 2] {
            let out = target.request(conn, t0 + ms(5));
            assert_eq!(
                only_msg(&out),
                Message::LeaseDenied {
                    why: DenyReason::Busy
                }
            );
            assert!(out.frames().next().is_none());
        }
        assert_eq!(target.active_id(), Some(id));
        // Tuts yang belum terlepas juga menolak (Busy) sampai dilepas.
        let mut failing = true;
        target.on_frame(
            Frame::Input {
                id,
                seq: 0,
                event: Input::Down(KEY),
            },
            t0,
            ok,
        );
        let out = target.end(EndReason::Locked, |_| {
            if failing {
                failing = false;
                Err(io::Error::other("x"))
            } else {
                Ok(())
            }
        });
        assert!(out
            .events
            .contains(&LeaseEvent::ReleaseFailed(io::ErrorKind::Other)));
        assert!(out.msgs().next().is_none());
        assert_eq!(
            only_msg(&target.request(1, t0 + ms(6))),
            Message::LeaseDenied {
                why: DenyReason::Busy
            }
        );
        let out = target.retry_releases(ok).unwrap();
        assert_eq!(
            only_msg(&out),
            Message::LeaseEnded {
                id,
                why: EndReason::Locked
            }
        );
        assert!(target.request(1, t0 + ms(7)).frames().count() == 2);
    }

    #[test]
    fn stale_ids_and_wrong_connection_close() {
        let t0 = Instant::now();
        let mut target = target();
        let (id, _) = granted(&target.request(3, t0));
        assert!(target.end_conn(4, EndReason::Error, ok).is_empty());
        assert_eq!(target.active_id(), Some(id));
        let out = target.on_frame(Frame::End { id: [0xee; 16] }, t0, ok);
        assert!(out.is_empty());
        assert_eq!(target.active_id(), Some(id));
        let out = target.end_conn(3, EndReason::Error, ok);
        assert_eq!(
            only_msg(&out),
            Message::LeaseEnded {
                id,
                why: EndReason::Error
            }
        );
    }

    // ---------------------------------------------------------------- pengendali

    fn start_active(c: &mut ControllerLease, t0: Instant) -> SessionId {
        assert_eq!(
            only_msg(&c.request(t0, FOCUS)),
            Message::LeaseRequest { purpose: FOCUS }
        );
        let id = [5; 16];
        let out = c.on_frame(Frame::Grant { id }, t0 + ms(10));
        assert_eq!(out.events, [LeaseEvent::Granted { id }]);
        id
    }

    #[test]
    fn controller_responds_at_once_when_challenge_arrives_after_heartbeat() {
        // Rute sarat: RTT (300 ms) > heartbeat (200 ms) -> siklus = RTT, bukan RTT + heartbeat.
        let t0 = Instant::now();
        let mut c = controller();
        let id = start_active(&mut c, t0);
        let mut now = t0 + ms(10);
        for round in 0..5u8 {
            now += ms(300);
            c.on_frame(
                Frame::Challenge {
                    id,
                    nonce: [round; 16],
                },
                now,
            );
            assert_eq!(c.next_deadline(), Some(now), "round {round}");
            assert_eq!(
                c.tick(now).frames().copied().collect::<Vec<_>>(),
                [Frame::Response {
                    id,
                    nonce: [round; 16]
                }]
            );
        }
        assert!(c.is_active());
    }

    #[test]
    fn controller_schedules_response_at_heartbeat_and_sequences_input() {
        let t0 = Instant::now();
        let mut c = controller();
        let id = start_active(&mut c, t0);
        let g = t0 + ms(10);
        assert_eq!(c.next_deadline(), Some(g + ms(750)));
        // Response pertama segera.
        let out = c.on_frame(Frame::Challenge { id, nonce: [8; 16] }, g + ms(100));
        assert!(out.is_empty());
        assert_eq!(c.next_deadline(), Some(g + ms(100)));
        assert_eq!(
            c.tick(g + ms(100)).frames().copied().collect::<Vec<_>>(),
            [Frame::Response { id, nonce: [8; 16] }]
        );
        // Berikutnya paling cepat heartbeat (200 ms) setelah Response terakhir (g+100).
        let out = c.on_frame(Frame::Challenge { id, nonce: [9; 16] }, g + ms(150));
        assert!(out.is_empty());
        assert_eq!(c.next_deadline(), Some(g + ms(300)));
        assert!(c.tick(g + ms(299)).is_empty());
        let out = c.tick(g + ms(300));
        assert_eq!(
            out.frames().copied().collect::<Vec<_>>(),
            [Frame::Response { id, nonce: [9; 16] }]
        );
        // Tenggat Challenge berikutnya dihitung dari waktu Response (g+300).
        assert_eq!(c.next_deadline(), Some(g + ms(300) + ms(750)));
        assert_eq!(
            c.input_frame(Input::Down(KEY)),
            Some(Frame::Input {
                id,
                seq: 0,
                event: Input::Down(KEY)
            })
        );
        assert!(matches!(
            c.input_frame(Input::Up(KEY)),
            Some(Frame::Input { seq: 1, .. })
        ));
        // End dari pengendali.
        let out = c.end(g + ms(400));
        assert_eq!(
            out.frames().copied().collect::<Vec<_>>(),
            [Frame::End { id }]
        );
        assert!(!c.is_active() && c.input_frame(Input::Down(KEY)).is_none());
    }

    #[test]
    fn challenge_flood_within_one_heartbeat_yields_one_response_with_last_nonce() {
        let t0 = Instant::now();
        let mut c = controller();
        let id = start_active(&mut c, t0);
        let g = t0 + ms(10);
        c.on_frame(Frame::Challenge { id, nonce: [0; 16] }, g);
        // Response pertama segera.
        assert_eq!(c.tick(g).frames().count(), 1);
        // 10 Challenge dalam satu heartbeat (200 ms): tepat satu Response, nonce terakhir.
        for k in 1..=10u8 {
            let out = c.on_frame(
                Frame::Challenge { id, nonce: [k; 16] },
                g + ms(k as u64 * 15),
            );
            assert!(out.is_empty(), "Challenge {k} tidak boleh langsung dijawab");
        }
        let mut responses = Vec::new();
        let mut now = g;
        while now <= g + ms(399) {
            responses.extend(c.tick(now).frames().copied());
            now += ms(1);
        }
        assert_eq!(
            responses,
            [Frame::Response {
                id,
                nonce: [10; 16]
            }]
        );
        assert!(c.is_active());
    }

    #[test]
    fn late_tick_does_not_shorten_challenge_deadline() {
        let t0 = Instant::now();
        let mut c = controller();
        let id = start_active(&mut c, t0);
        let g = t0 + ms(10);
        c.on_frame(Frame::Challenge { id, nonce: [1; 16] }, g);
        assert_eq!(c.tick(g).frames().count(), 1);
        c.on_frame(Frame::Challenge { id, nonce: [2; 16] }, g + ms(50));
        // Jadwal g+200, tetapi router baru memanggil tick 120 ms terlambat.
        let sent = g + ms(320);
        assert_eq!(
            c.tick(sent).frames().copied().collect::<Vec<_>>(),
            [Frame::Response { id, nonce: [2; 16] }]
        );
        assert_eq!(c.next_deadline(), Some(sent + ms(750)));
        assert!(c.tick(sent + ms(749)).is_empty());
        assert_eq!(
            c.tick(sent + ms(750)).events,
            [LeaseEvent::Expired(ExpireCause::Challenge)]
        );
    }

    #[test]
    fn target_stops_sending_challenge_expires_exactly_on_time() {
        let t0 = Instant::now();
        let mut c = controller();
        let id = start_active(&mut c, t0);
        let g = t0 + ms(10);
        c.on_frame(Frame::Challenge { id, nonce: [1; 16] }, g);
        let out = c.tick(g); // Response pertama segera
        assert_eq!(out.frames().count(), 1);
        let by = g + ms(750);
        assert!(c.tick(by - Duration::from_nanos(1)).is_empty());
        let out = c.tick(by);
        assert_eq!(out.events, [LeaseEvent::Expired(ExpireCause::Challenge)]);
        assert_eq!(
            out.frames().copied().collect::<Vec<_>>(),
            [Frame::End { id }]
        );
        assert!(!c.is_active());
        assert_eq!(c.next_deadline(), None);
    }

    #[test]
    fn grant_without_challenge_expires() {
        let t0 = Instant::now();
        let mut c = controller();
        start_active(&mut c, t0);
        let by = t0 + ms(10) + ms(750);
        assert!(c.tick(by - ms(1)).is_empty());
        let out = c.tick(by);
        assert_eq!(
            out.events,
            [LeaseEvent::Expired(ExpireCause::FirstChallenge)]
        );
    }

    #[test]
    fn grant_never_arrives_expires_then_late_grant_gets_end() {
        let t0 = Instant::now();
        let mut c = controller();
        c.request(t0, FOCUS);
        assert!(c.tick(t0 + ms(499)).is_empty());
        let out = c.tick(t0 + ms(500));
        assert_eq!(out.events, [LeaseEvent::Expired(ExpireCause::Grant)]);
        assert!(!c.is_active() && c.is_pending());
        // Grant terlambat: dijawab End, tidak pernah Granted.
        let id = [8; 16];
        let out = c.on_frame(Frame::Grant { id }, t0 + ms(600));
        assert_eq!(
            out.frames().copied().collect::<Vec<_>>(),
            [Frame::End { id }]
        );
        assert!(out.events.is_empty());
        assert!(!c.is_active() && !c.is_pending());
        // Challenge/LeaseEnded dari tujuan setelahnya diabaikan.
        assert!(c
            .on_frame(Frame::Challenge { id, nonce: [0; 16] }, t0 + ms(601))
            .is_empty());
        assert!(c
            .on_message(
                &Message::LeaseEnded {
                    id,
                    why: EndReason::Released
                },
                t0 + ms(602)
            )
            .is_empty());
    }

    #[test]
    fn late_grant_detected_even_without_prior_tick() {
        let t0 = Instant::now();
        let mut c = controller();
        c.request(t0, FOCUS);
        let id = [8; 16];
        let out = c.on_frame(Frame::Grant { id }, t0 + ms(500));
        assert!(!out.events.contains(&LeaseEvent::Granted { id }));
        assert!(out
            .events
            .contains(&LeaseEvent::Expired(ExpireCause::Grant)));
        assert_eq!(
            out.frames().copied().collect::<Vec<_>>(),
            [Frame::End { id }]
        );
    }

    #[test]
    fn denied_resolves_pending_and_late_denied_clears_stale() {
        let t0 = Instant::now();
        let mut c = controller();
        c.request(t0, FOCUS);
        let out = c.on_message(
            &Message::LeaseDenied {
                why: DenyReason::Busy,
            },
            t0 + ms(5),
        );
        assert_eq!(
            out.events,
            [LeaseEvent::Denied {
                why: DenyReason::Busy
            }]
        );
        assert!(!c.is_pending());
        // Kedaluwarsa lalu Denied terlambat.
        c.request(t0 + ms(10), FOCUS);
        c.tick(t0 + ms(510));
        assert!(c.is_pending());
        let out = c.on_message(
            &Message::LeaseDenied {
                why: DenyReason::Locked,
            },
            t0 + ms(600),
        );
        assert!(out.events.is_empty());
        assert!(!c.is_pending());
        assert_eq!(c.request(t0 + ms(601), FOCUS).msgs().count(), 1);
    }

    #[test]
    fn reselect_same_peer_is_held_until_old_request_resolves() {
        let t0 = Instant::now();
        let mut c = controller();
        c.request(t0, FOCUS);
        c.tick(t0 + ms(500));
        // Pilih ulang peer sama sebelum yang lama terselesaikan: ditahan.
        let out = c.request(t0 + ms(600), LeasePurpose::Broadcast { monitor: 2 });
        assert_eq!(out.events, [LeaseEvent::Held]);
        assert!(out.send.is_empty());
        // Grant lama tiba: End dahulu, lalu LeaseRequest yang ditahan (urutan terjaga).
        let id = [3; 16];
        let out = c.on_frame(Frame::Grant { id }, t0 + ms(700));
        assert_eq!(
            out.send,
            [
                Outbound::Frame(Frame::End { id }),
                Outbound::Msg(Message::LeaseRequest {
                    purpose: LeasePurpose::Broadcast { monitor: 2 }
                })
            ]
        );
        assert!(c.is_pending() && !c.is_active());
        // Permintaan baru punya tenggat grant sendiri dari saat dikirim.
        assert_eq!(c.next_deadline(), Some(t0 + ms(700) + ms(500)));
        let out = c.on_frame(Frame::Grant { id: [4; 16] }, t0 + ms(710));
        assert_eq!(out.events, [LeaseEvent::Granted { id: [4; 16] }]);
    }

    #[test]
    fn stale_unresolved_for_1500ms_closes_connection() {
        let t0 = Instant::now();
        let mut c = controller();
        c.request(t0, FOCUS);
        c.tick(t0 + ms(500));
        c.request(t0 + ms(900), FOCUS); // ditahan
        assert_eq!(c.next_deadline(), Some(t0 + ms(2000)));
        assert!(c.tick(t0 + ms(1999)).is_empty());
        let out = c.tick(t0 + ms(2000));
        assert_eq!(out.events, [LeaseEvent::CloseConnection]);
        assert!(c.is_closed());
        assert_eq!(c.next_deadline(), None);
        assert_eq!(
            c.request(t0 + ms(2001), FOCUS).events,
            [LeaseEvent::CloseConnection]
        );
    }

    #[test]
    fn request_while_requested_or_active_is_busy_and_abandon_goes_stale() {
        let t0 = Instant::now();
        let mut c = controller();
        c.request(t0, FOCUS);
        assert_eq!(c.request(t0, FOCUS).events, [LeaseEvent::Busy]);
        // Pengendali meninggalkan permintaan: Grant yang datang dijawab End.
        c.end(t0 + ms(100));
        let id = [6; 16];
        let out = c.on_frame(Frame::Grant { id }, t0 + ms(200));
        assert_eq!(
            out.frames().copied().collect::<Vec<_>>(),
            [Frame::End { id }]
        );
        assert!(!c.is_active());
        let id = start_active(&mut c, t0 + ms(300));
        assert_eq!(c.request(t0, FOCUS).events, [LeaseEvent::Busy]);
        // LeaseEnded dari tujuan mengakhiri lease.
        let out = c.on_message(
            &Message::LeaseEnded {
                id,
                why: EndReason::Takeover,
            },
            t0 + ms(400),
        );
        assert_eq!(
            out.events,
            [LeaseEvent::Ended {
                id,
                why: EndReason::Takeover
            }]
        );
        assert!(!c.is_active());
    }

    // ---------------------------------------------------------------- pasangan

    #[test]
    fn controller_and_target_pair_up_through_a_full_cycle() {
        let t0 = Instant::now();
        let mut target = target();
        let mut c = controller();
        c.request(t0, FOCUS);
        let out = target.request(1, t0 + ms(1));
        let (lease_id, _) = granted(&out);
        let mut now = t0 + ms(2);
        for f in out.frames() {
            c.on_frame(*f, now);
        }
        assert!(c.is_active());
        let mut applied = Vec::new();
        // Tiga siklus heartbeat penuh tanpa kedaluwarsa di kedua sisi.
        for round in 0..3 {
            now += ms(200);
            for f in c.tick(now).frames() {
                let out = target.on_frame(*f, now, |e| {
                    applied.push(e);
                    Ok(())
                });
                for f in out.frames() {
                    c.on_frame(*f, now);
                }
            }
            assert!(c.is_active(), "round {round}");
            let f = c.input_frame(Input::Down(Control::Key(round))).unwrap();
            target.on_frame(f, now, |e| {
                applied.push(e);
                Ok(())
            });
        }
        assert_eq!(applied.len(), 3);
        // Pengendali mengakhiri: tujuan melepas lalu mengakui Released.
        let end = c.end(now);
        let mut releases = Vec::new();
        let out = target.on_frame(*end.frames().next().unwrap(), now, |e| {
            releases.push(e);
            Ok(())
        });
        assert_eq!(releases.len(), 3);
        assert_eq!(
            only_msg(&out),
            Message::LeaseEnded {
                id: lease_id,
                why: EndReason::Released
            }
        );
        assert!(!c.is_active());
    }
}
