//! Mesin status lease tanpa I/O (`TargetLease`, `ControllerLease`, WS-12/D-05).
//!
//! Mesin baru hanya menerima frame/pesan + waktu (`Instant` disuntik pemanggil) dan
//! mengembalikan `Out { send: Vec<Outbound>, events: Vec<LeaseEvent> }`: `send` berisi
//! frame lease (`Outbound::Frame`) dan pesan (`Outbound::Msg`) dalam URUTAN KIRIM;
//! `events` memberi tahu pemilik (Granted, Ended, Denied, Expired, CloseConnection, ...).
//! Loop pemanggil: tunggu sampai `next_deadline()`, panggil `tick(now)`, kirim `send`.
//! Tidak ada soket, thread, tidur, atau `Instant::now()` di dalam mesin.
use crate::lease::{Control, Input, Receiver, Session};
use crate::proto::{
    DenyReason, EndReason, FrameTag, InputKind, LeasePurpose, LeaseTiming, Message,
};
use ring::rand::{SecureRandom, SystemRandom};
use std::collections::BTreeSet;
use std::io;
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

// ------------------------------------------------------------------------------------------
// Mesin status lease tanpa I/O.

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

/// Tenggat pengendali yang habis.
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

/// Batas atas masa lease.
pub const MAX_LEASE_LIFETIME: Duration = Duration::from_millis(1500);
/// Permintaan kedaluwarsa-tertunda yang tak terselesaikan sejak habis waktu selama ini
/// → `LeaseEvent::CloseConnection`.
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

// A challenge already in flight can trigger one last scheduled response
// after the target stops. Reserve a slow heartbeat (400 ms) inside the
// 1500 ms budget for that response. The controller still tolerates a full
// 750 ms round trip plus scheduling jitter. Target and grant timers are
// independent, and faster routes keep their shorter deadlines.
const MAX_CHALLENGE_WAIT: Duration = Duration::from_millis(1100);

/// Sisi pengendali: SATU instance per koneksi kendali (satu permintaan tertunda per
/// koneksi, D-05 butir 4). Loop pemanggil: `tick(now)` pada `next_deadline()`, kirim
/// isi `Out::send` berurutan, tangani `Out::events`.
///
/// Nomor urut input: satu lease HANYA memakai SATU sumber seq. Produksi: `MuxHandle::send_input`
/// (mux yang memberi `seq`) dan `input_frame` TIDAK dipakai. Jalur tanpa mux/tes: `input_frame`
/// memberi seq monoton mulai 0.
pub struct ControllerLease {
    heartbeat: Duration,
    challenge_timeout: Duration,
    grant_timeout: Duration,
    state: CState,
    queued: Option<LeasePurpose>,
}

impl ControllerLease {
    /// `None` bila `timing` tak sah (lihat `TargetLease::new`).
    pub fn new(timing: LeaseTiming) -> Option<Self> {
        valid_timing(timing).then_some(Self {
            challenge_timeout: timing.0.min(MAX_CHALLENGE_WAIT),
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
                    let Some(challenge_by) = now.checked_add(self.challenge_timeout) else {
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
                        // Start at the actual response. A delayed tick does
                        // not consume time reserved for the next challenge.
                        a.challenge_by = now.checked_add(self.challenge_timeout).unwrap_or(now);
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

    /// Batalkan permintaan yang belum dikirim karena menunggu respons lama.
    #[cfg(any(feature = "net", test))]
    pub(crate) fn cancel_queued(&mut self) {
        self.queued = None;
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
mod tests;

#[cfg(test)]
mod lease_engine_tests;
