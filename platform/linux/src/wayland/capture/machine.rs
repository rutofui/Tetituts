//! Inti MURNI capture Wayland (WS-72 S-CAP): mesin keadaan aktivasi/penghalang, pemetaan event
//! libei -> `Captured`, deteksi chord, watchdog, pelacakan tuts tertahan, antrean penuh.
//! Tanpa `cfg` dan tanpa ashpd/reis: dites di host dengan event tiruan. `os.rs` (hanya Linux)
//! hanya menyuapkan sinyal portal dan event libei ke sini lalu menjalankan [`ReleaseOp`].
//!
//! Keputusan yang dicatat di sini (konsisten dengan `src/ports.rs`, U-3):
//! - `rev` pada `Activated` = `rev` pada `set_barriers` terakhir yang BERHASIL dan masih berlaku
//!   ([`Core::commit_barriers`]). Aktivasi tanpa penghalang terpasang, atau dari penghalang yang
//!   tak dikenal, DITOLAK: capture dilepas segera (tidak dilaporkan ke engine) supaya tidak ada
//!   penangkapan yang tak diketahui engine.
//! - `ZonesChanged`: portal memasang ulang himpunan penghalang terkini dengan `rev` YANG SAMA ke
//!   `zone_set` baru; bila gagal, penghalang dibatalkan ([`Core::clear_barriers`]) dan tidak ada
//!   aktivasi sampai engine memanggil `set_barriers` lagi dengan `rev` baru. Aktivasi dengan `rev`
//!   lama dibuang router; ini bukan tugas adaptor.
//! - id penghalang engine (`>= 1`) dipakai apa adanya sebagai `BarrierID` portal (identitas =
//!   bijeksi); id 0 ditolak.
//! - Aktivasi, deaktivasi, chord, watchdog, dan antrean penuh semuanya menurunkan `active` di
//!   bawah satu kunci; `Deactivated` yang terlambat untuk aktivasi lama diabaikan.

// Di non-Linux `os.rs` hanya rintisan, jadi sebagian besar inti tampak tak terpakai di sana.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::wayland::keymap::{ei_to_scroll, evdev_to_button, evdev_to_usage, ScrollAccum};
use std::collections::{BTreeSet, VecDeque};
use std::io;
use std::num::NonZeroU32;
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};
use tetituts::lease::{Control, Input};
use tetituts::ports::CaptureSettings;
use tetituts::ports::{Barrier, Captured, ChordAction, ChordMods, ForceReason, StopReason};

/// Antrean engine macet selama ini -> turun ke `Observe` + `ForceLocal(Overflow)`.
pub(crate) const OVERFLOW_AFTER: Duration = Duration::from_millis(250);
/// Batas keras panjang backlog (pagar memori; lewat -> perlakuan sama dengan macet).
pub(crate) const BACKLOG_MAX: usize = 4096;
/// Faktor skala delta gerak libei -> piksel logis K-1 (KT-9 M1: piksel logis, tanpa akselerasi
/// tambahan = 1.0). Kalibrasi pada compositor nyata di GF-WL (GNOME/KDE); jika ternyata M2,
/// ubah konstanta ini (sisa pecahan sudah dibawa antar-event, jadi gerak lambat tidak hilang).
pub(crate) const MOTION_SCALE: f64 = 1.0;

/// Segmen penghalang format portal: (id, (x1, y1, x2, y2)).
pub(crate) type PortalBarrier = (NonZeroU32, (i32, i32, i32, i32));

/// Konversi `Barrier` K-3 -> penghalang portal. `InvalidInput` untuk id 0, id ganda, atau segmen
/// tidak sejajar sumbu (aturan U-3(a)). Himpunan kosong sah (membersihkan semua penghalang).
pub(crate) fn to_portal(barriers: &[Barrier]) -> io::Result<Vec<PortalBarrier>> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidInput, m);
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(barriers.len());
    for b in barriers {
        let id = NonZeroU32::new(b.id)
            .ok_or_else(|| bad("Input capture: a barrier ID cannot be 0".into()))?;
        if !seen.insert(b.id) {
            return Err(bad(format!("capture: id penghalang {} ganda", b.id)));
        }
        if b.x1 != b.x2 && b.y1 != b.y2 {
            return Err(bad(format!(
                "Input capture: barrier {} is not axis-aligned",
                b.id
            )));
        }
        out.push((id, (b.x1, b.y1, b.x2, b.y2)));
    }
    Ok(out)
}

/// Router IDs are local to a revision. Only a single, identical segment
/// in the other set can safely replace an old ID.
#[cfg(target_os = "linux")]
pub(crate) fn matching_id(edge: &Barrier, other: &[Barrier]) -> Option<u32> {
    let mut found = other
        .iter()
        .filter(|b| (b.x1, b.y1, b.x2, b.y2) == (edge.x1, edge.y1, edge.x2, edge.y2));
    let id = found.next()?.id;
    found.next().is_none().then_some(id)
}

/// Galat himpunan penghalang yang ditolak compositor (semua-atau-tidak; pesan memuat id).
pub(crate) fn failed_barriers_error(failed: &[u32]) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("Input capture: the compositor rejected barrier IDs {failed:?}"),
    )
}

// ---------------------------------------------------------------- kotak surat (utas -> loop async)

/// Antrean perintah ke loop portal yang dapat di-`poll` tanpa crate futures: pengirim di utas mana
/// pun, penerima satu (loop portal).
pub(crate) struct Mailbox<T> {
    inner: Mutex<MailInner<T>>,
}

struct MailInner<T> {
    q: VecDeque<T>,
    waker: Option<Waker>,
    closed: bool,
}

impl<T> Mailbox<T> {
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(MailInner {
                q: VecDeque::new(),
                waker: None,
                closed: false,
            }),
        }
    }

    /// `Err(item)` bila kotak sudah ditutup.
    pub(crate) fn send(&self, item: T) -> Result<(), T> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.closed {
            return Err(item);
        }
        g.q.push_back(item);
        if let Some(w) = g.waker.take() {
            w.wake();
        }
        Ok(())
    }

    /// Setelah ini `send` gagal dan penerima mendapat `None` begitu kotak kosong.
    pub(crate) fn close(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.closed = true;
        if let Some(w) = g.waker.take() {
            w.wake();
        }
    }

    pub(crate) fn poll_recv(&self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(item) = g.q.pop_front() {
            return Poll::Ready(Some(item));
        }
        if g.closed {
            return Poll::Ready(None);
        }
        g.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

// ---------------------------------------------------------------- pemancar (antrean penuh)

/// Pengirim ke engine yang tidak pernah memblokir (U-3(n)). `Motion`/`Scroll` bertetangga digabung
/// (delta dijumlahkan) di backlog; yang lain tidak dibuang dan tidak dilangkahi (urutan terjaga).
struct Emitter {
    tx: SyncSender<Captured>,
    backlog: VecDeque<Captured>,
    since: Option<Instant>,
    dead: bool,
}

impl Emitter {
    fn new(tx: SyncSender<Captured>) -> Self {
        Self {
            tx,
            backlog: VecDeque::new(),
            since: None,
            dead: false,
        }
    }

    fn merge(tail: &mut Captured, new: &Captured) -> bool {
        match (tail, new) {
            (
                Captured::Input {
                    input: Input::Motion { dx, dy },
                    at,
                },
                Captured::Input {
                    input: Input::Motion { dx: ndx, dy: ndy },
                    at: nat,
                },
            ) => {
                *dx = dx.saturating_add(*ndx);
                *dy = dy.saturating_add(*ndy);
                *at = *nat;
                true
            }
            (
                Captured::Input {
                    input: Input::Scroll { dx, dy },
                    at,
                },
                Captured::Input {
                    input: Input::Scroll { dx: ndx, dy: ndy },
                    at: nat,
                },
            ) => {
                *dx = dx.saturating_add(*ndx);
                *dy = dy.saturating_add(*ndy);
                *at = *nat;
                true
            }
            _ => false,
        }
    }

    fn push(&mut self, c: Captured, now: Instant) {
        if self.dead {
            return;
        }
        if let Some(tail) = self.backlog.back_mut() {
            if !Self::merge(tail, &c) {
                self.backlog.push_back(c);
            }
            self.drain(now);
            return;
        }
        match self.tx.try_send(c) {
            Ok(()) => {}
            Err(TrySendError::Full(c)) => {
                self.backlog.push_back(c);
                self.since = Some(now);
            }
            Err(TrySendError::Disconnected(_)) => self.dead = true,
        }
    }

    fn drain(&mut self, now: Instant) {
        while let Some(front) = self.backlog.front().copied() {
            match self.tx.try_send(front) {
                Ok(()) => {
                    self.backlog.pop_front();
                    self.since = Some(now); // ada kemajuan: ambang dihitung ulang dari sini
                }
                Err(TrySendError::Full(_)) => break,
                Err(TrySendError::Disconnected(_)) => {
                    self.dead = true;
                    self.backlog.clear();
                    break;
                }
            }
        }
        if self.backlog.is_empty() {
            self.since = None;
        }
    }

    fn overflowed(&self, now: Instant) -> bool {
        self.backlog.len() > BACKLOG_MAX
            || self
                .since
                .is_some_and(|s| now.saturating_duration_since(s) > OVERFLOW_AFTER)
    }

    /// Buang backlog (kecuali `Stopped`); dipakai sesaat sebelum `ForceLocal(Overflow)`.
    fn clear_for_overflow(&mut self) {
        self.backlog.retain(|c| matches!(c, Captured::Stopped(_)));
    }

    fn only_overflow_marker(&self) -> bool {
        matches!(
            self.backlog.front(),
            Some(Captured::ForceLocal(ForceReason::Overflow))
        ) && self.backlog.len() == 1
    }
}

// ---------------------------------------------------------------- inti

/// Aktivasi compositor yang sedang berlaku.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Active {
    /// `activation_id` portal; 0 = portal tidak memberi id (dilepas tanpa id).
    pub(crate) id: u32,
    pub(crate) barrier: u32,
    pub(crate) since: Instant,
    /// Revision and crossing point while waiting for the matching EIS sequence.
    pending: Option<(u32, i32, i32)>,
}

/// Efek yang harus dijalankan pemanggil di luar kunci: `Release` portal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ReleaseOp {
    pub(crate) activation: Option<u32>,
    pub(crate) at: Option<(f64, f64)>,
}

const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(1);

struct Installed {
    rev: u32,
    barriers: Vec<Barrier>,
}

pub(crate) struct Core {
    ctl: CaptureSettings,
    out: Emitter,
    active: Option<Active>,
    early_sequence: Option<(u32, Instant)>,
    installed: Option<Installed>,
    held: BTreeSet<Control>,
    motion_rem: (f64, f64),
    scroll: ScrollAccum,
    frame_delta: (f32, f32),
    frame_discrete: (i32, i32),
    frame_has_discrete: bool,
    unmapped: u64,
    stopped: bool,
}

fn release_op(a: Active, at: Option<(f64, f64)>) -> ReleaseOp {
    ReleaseOp {
        activation: (a.id != 0).then_some(a.id),
        at,
    }
}

/// HID usage modifier (0xE0..=0xE7) -> bit `ChordMods` pada `mods()`.
fn is_modifier(usage: u16) -> bool {
    (0xE0..=0xE7).contains(&usage)
}

impl Core {
    pub(crate) fn new(tx: SyncSender<Captured>) -> Self {
        Self {
            ctl: CaptureSettings::default(),
            out: Emitter::new(tx),
            active: None,
            early_sequence: None,
            installed: None,
            held: BTreeSet::new(),
            motion_rem: (0.0, 0.0),
            scroll: ScrollAccum::new(),
            frame_delta: (0.0, 0.0),
            frame_discrete: (0, 0),
            frame_has_discrete: false,
            unmapped: 0,
            stopped: false,
        }
    }

    pub(crate) fn ctl(&mut self) -> &mut CaptureSettings {
        &mut self.ctl
    }

    /// Jumlah event tuts/tombol libei yang tak terpetakan dan dilewati (hanya dibaca tes; belum ada
    /// jalur log/statistik di port).
    #[cfg(test)]
    pub(crate) fn unmapped(&self) -> u64 {
        self.unmapped
    }

    pub(crate) fn active(&self) -> Option<Active> {
        self.active
    }

    /// Penerima engine sudah di-drop: sumber tak berguna lagi.
    pub(crate) fn is_dead(&self) -> bool {
        self.out.dead
    }

    fn end_active(&mut self) {
        self.active = None;
        self.held.clear();
        self.motion_rem = (0.0, 0.0);
        self.scroll.reset();
        self.frame_delta = (0.0, 0.0);
        self.frame_discrete = (0, 0);
        self.frame_has_discrete = false;
    }

    fn mods(&self) -> ChordMods {
        let has = |a: u16, b: u16| {
            self.held.contains(&Control::Key(a)) || self.held.contains(&Control::Key(b))
        };
        ChordMods {
            ctrl: has(0xE0, 0xE4),
            shift: has(0xE1, 0xE5),
            alt: has(0xE2, 0xE6),
            meta: has(0xE3, 0xE7),
        }
    }

    // ---- penghalang

    /// Himpunan berhasil dipasang di compositor dengan `rev` ini.
    pub(crate) fn commit_barriers(&mut self, rev: u32, barriers: &[Barrier]) {
        self.installed = Some(Installed {
            rev,
            barriers: barriers.to_vec(),
        });
    }

    /// Himpunan tidak berlaku lagi (gagal/dibatalkan zona): tanpa aktivasi sampai `set_barriers`.
    pub(crate) fn clear_barriers(&mut self) {
        self.installed = None;
        self.early_sequence = None;
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn barriers(&self) -> &[Barrier] {
        self.installed.as_ref().map_or(&[], |set| &set.barriers)
    }

    /// On Mutter 46–48 the physical grant stays armed. Keep the current
    /// activation only if its original segment is still uniquely reachable.
    #[cfg(target_os = "linux")]
    pub(crate) fn retain_activation(
        &mut self,
        now: Instant,
        rev: u32,
        next: &[Barrier],
    ) -> Option<ReleaseOp> {
        let mut a = self.active?;
        let mapped = self
            .barriers()
            .iter()
            .find(|b| b.id == a.barrier)
            .and_then(|b| matching_id(b, next));
        if let Some(id) = mapped {
            a.barrier = id;
            if let Some((pending_rev, ..)) = a.pending.as_mut() {
                *pending_rev = rev;
            }
            self.active = Some(a);
            return None;
        }
        self.compositor_released(now);
        Some(release_op(a, None))
    }

    /// Himpunan terkini (untuk dipasang ulang saat `ZonesChanged`).
    pub(crate) fn installed(&self) -> Option<(u32, Vec<Barrier>)> {
        self.installed.as_ref().map(|i| (i.rev, i.barriers.clone()))
    }

    // ---- sinyal portal

    /// The portal and EIS use independent sockets. Either one can arrive
    /// first, and a keyboard and a pointer can each announce the same start.
    pub(crate) fn emulating(&mut self, now: Instant, sequence: u32) {
        if let Some(a) = self.active.filter(|a| a.id == sequence) {
            if now.saturating_duration_since(a.since) < ACTIVATION_TIMEOUT {
                self.confirm_activation(now);
            }
        } else {
            self.early_sequence = Some((sequence, now));
        }
    }

    fn confirm_activation(&mut self, now: Instant) {
        let Some(a) = self.active.as_mut() else {
            return;
        };
        if let Some((rev, x, y)) = a.pending.take() {
            self.out.push(
                Captured::Activated {
                    rev,
                    activation: u64::from(a.id),
                    barrier: a.barrier,
                    x,
                    y,
                },
                now,
            );
        }
    }

    /// `Activated`. `Some(op)` = aktivasi ditolak, pemanggil harus melepasnya di portal.
    pub(crate) fn activated(
        &mut self,
        now: Instant,
        id: Option<u32>,
        pos: Option<(f32, f32)>,
        barrier: Option<u32>,
    ) -> Option<ReleaseOp> {
        if self.stopped {
            return None;
        }
        let activation = id.filter(|&i| i != 0);
        // A repeated signal is still the same grab. Reinitializing it
        // would forget held keys and wait for an EIS start already consumed.
        if self.active.is_some_and(|a| Some(a.id) == activation) {
            return None;
        }
        let early = self
            .early_sequence
            .take()
            .filter(|(_, at)| now.saturating_duration_since(*at) < ACTIVATION_TIMEOUT);
        let reject_at = pos.map(|(x, y)| (f64::from(x), f64::from(y)));
        let Some(inst) = &self.installed else {
            return Some(ReleaseOp {
                activation,
                at: reject_at,
            });
        };
        let Some(seg) = barrier.and_then(|b| inst.barriers.iter().find(|s| s.id == b).copied())
        else {
            return Some(ReleaseOp {
                activation,
                at: reject_at,
            });
        };
        let rev = inst.rev;
        // I3: tanpa cursor_position -> titik tengah segmen.
        let (x, y) = match pos {
            Some((x, y)) => (x.round() as i32, y.round() as i32),
            None => (
                ((i64::from(seg.x1) + i64::from(seg.x2)) / 2) as i32,
                ((i64::from(seg.y1) + i64::from(seg.y2)) / 2) as i32,
            ),
        };
        if self.live() {
            // A newer grab supersedes the previous one even when its
            // Deactivated signal is still queued on the portal socket.
            self.compositor_released(now);
        } else {
            self.end_active();
        }
        self.active = Some(Active {
            id: id.unwrap_or(0),
            barrier: seg.id,
            since: now,
            pending: Some((rev, x, y)),
        });
        if activation.is_none() || activation == early.map(|(sequence, _)| sequence) {
            self.confirm_activation(now);
        }
        None
    }

    /// `Deactivated`: hanya aktivasi yang sama (atau tanpa id) yang berarti compositor melepas.
    pub(crate) fn deactivated(&mut self, now: Instant, id: Option<u32>) {
        if id.is_none() || self.early_sequence.is_some_and(|(seq, _)| Some(seq) == id) {
            self.early_sequence = None;
        }
        let Some(a) = self.active else { return };
        if id.is_some_and(|i| i != a.id) {
            return; // pemberitahuan terlambat untuk aktivasi lama
        }
        self.compositor_released(now);
    }

    /// `Disabled` oleh compositor: bila sedang aktif -> `ForceLocal(CompositorReleased)`.
    /// Pemanggil lalu `Enable` ulang.
    pub(crate) fn disabled(&mut self, now: Instant) {
        self.early_sequence = None;
        if self.active.is_some() {
            self.compositor_released(now);
        }
    }

    fn compositor_released(&mut self, now: Instant) {
        self.end_active();
        if !self.stopped {
            self.out
                .push(Captured::ForceLocal(ForceReason::CompositorReleased), now);
        }
    }

    /// `Session.Closed` (izin dicabut/ditolak, T-10) -> `Stopped(PermissionLost)`.
    pub(crate) fn closed(&mut self, now: Instant) {
        self.stop_with(StopReason::PermissionLost, now);
    }

    /// Galat D-Bus/EIS putus tanpa `Closed` -> `Stopped(Fatal)`.
    pub(crate) fn fatal(&mut self, now: Instant) {
        self.stop_with(StopReason::Fatal, now);
    }

    fn stop_with(&mut self, reason: StopReason, now: Instant) {
        if self.stopped {
            return;
        }
        self.end_active();
        self.stopped = true;
        self.out.push(Captured::Stopped(reason), now);
    }

    /// `stop()` oleh engine: tidak ada lagi event, termasuk `Stopped`.
    pub(crate) fn begin_stop(&mut self) {
        self.stopped = true;
        self.end_active();
    }

    // ---- event libei (hanya saat aktif)

    fn live(&self) -> bool {
        self.active.is_some_and(|a| a.pending.is_none()) && !self.stopped
    }

    pub(crate) fn motion(&mut self, now: Instant, dx: f32, dy: f32) {
        if !self.live() || !dx.is_finite() || !dy.is_finite() {
            return;
        }
        let rx = self.motion_rem.0 + f64::from(dx) * MOTION_SCALE;
        let ry = self.motion_rem.1 + f64::from(dy) * MOTION_SCALE;
        let (ix, iy) = (rx.trunc(), ry.trunc());
        self.motion_rem = (rx - ix, ry - iy);
        if ix != 0.0 || iy != 0.0 {
            self.out.push(
                Captured::Input {
                    input: Input::Motion {
                        dx: ix as i32,
                        dy: iy as i32,
                    },
                    at: now,
                },
                now,
            );
        }
    }

    pub(crate) fn button(&mut self, now: Instant, code: u32, pressed: bool) {
        if !self.live() {
            return;
        }
        let Some(b) = evdev_to_button(code) else {
            self.unmapped += 1;
            return;
        };
        self.control(now, Control::Button(b), pressed);
    }

    fn control(&mut self, now: Instant, c: Control, pressed: bool) {
        let input = if pressed {
            self.held.insert(c);
            Input::Down(c)
        } else {
            self.held.remove(&c);
            Input::Up(c)
        };
        self.out.push(Captured::Input { input, at: now }, now);
    }

    /// Tuts libei (kode evdev). `Some(op)` = chord terdeteksi: capture sudah diturunkan di sini
    /// (gagal-terbuka), pemanggil melepas di portal. `Down`, auto-repeat, dan `Up` tuts chord
    /// tidak pernah diteruskan (setelah chord `active` kosong, event sisanya dibuang).
    pub(crate) fn key(&mut self, now: Instant, code: u32, pressed: bool) -> Option<ReleaseOp> {
        if !self.live() {
            return None;
        }
        let Some(usage) = evdev_to_usage(code) else {
            self.unmapped += 1;
            return None;
        };
        if pressed && !is_modifier(usage) && self.ctl.chord().matches(self.mods(), usage) {
            let a = self.active?;
            self.end_active();
            self.out
                .push(Captured::Chord(ChordAction::ReturnLocal), now);
            return Some(release_op(a, None));
        }
        self.control(now, Control::Key(usage), pressed);
        None
    }

    pub(crate) fn scroll_discrete(&mut self, dx: i32, dy: i32) {
        if !self.live() {
            return;
        }
        self.frame_discrete.0 = self.frame_discrete.0.saturating_add(dx);
        self.frame_discrete.1 = self.frame_discrete.1.saturating_add(dy);
        self.frame_has_discrete = true;
    }

    pub(crate) fn scroll_delta(&mut self, dx: f32, dy: f32) {
        if !self.live() {
            return;
        }
        self.frame_delta.0 += dx;
        self.frame_delta.1 += dy;
    }

    /// `scroll_stop`/`scroll_cancel`: buang sisa pecahan agar tak bocor ke gestur berikut.
    pub(crate) fn scroll_stop(&mut self) {
        self.scroll.reset();
    }

    /// Akhir frame libei: scroll diskrit didahulukan; bila frame yang sama juga membawa delta
    /// kontinu dari roda yang sama, delta dibuang (hindari scroll ganda; GF-WL memastikan).
    pub(crate) fn frame(&mut self, now: Instant) {
        if !self.live() {
            return;
        }
        let (sx, sy) = if self.frame_has_discrete {
            ei_to_scroll(self.frame_discrete.0, self.frame_discrete.1)
        } else if self.frame_delta != (0.0, 0.0) {
            self.scroll.push(self.frame_delta.0, self.frame_delta.1)
        } else {
            (0, 0)
        };
        self.frame_delta = (0.0, 0.0);
        self.frame_discrete = (0, 0);
        self.frame_has_discrete = false;
        if sx != 0 || sy != 0 {
            self.out.push(
                Captured::Input {
                    input: Input::Scroll { dx: sx, dy: sy },
                    at: now,
                },
                now,
            );
        }
    }

    // ---- kendali engine

    /// `Suppress` hanya bermakna saat compositor sedang mengaktifkan (U-3(d)).
    pub(crate) fn check_suppress(&self) -> io::Result<()> {
        if self.live() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "wayland::capture: the compositor must activate input capture before the client can suppress input (T-8)",
            ))
        }
    }

    /// `release(activation, at)`: `None` = abaikan (tak aktif, atau aktivasi lama). `Some` = capture
    /// sudah diturunkan di sini; pemanggil melepas di portal dan, bila gagal, [`Core::restore`].
    pub(crate) fn plan_release(
        &mut self,
        activation: Option<u64>,
        at: Option<(i32, i32)>,
    ) -> Option<(Active, ReleaseOp)> {
        let a = self.active?;
        if activation.is_some_and(|x| x != u64::from(a.id)) {
            return None;
        }
        self.end_active();
        let at = at.map(|(x, y)| (f64::from(x), f64::from(y)));
        Some((a, release_op(a, at)))
    }

    /// Pelepasan di portal gagal: aktivasi dianggap masih berlaku (bila belum tergantikan).
    pub(crate) fn restore(&mut self, a: Active) {
        if self.active.is_none() && !self.stopped {
            self.active = Some(a);
        }
    }

    /// Terlacak dari event sejak aktivasi; tak aktif -> `false`.
    pub(crate) fn any_held(&self) -> bool {
        self.live() && !self.held.is_empty()
    }

    // ---- waktu

    /// Dipanggil berkala: kuras backlog, watchdog, antrean macet. `Some(op)` = capture diturunkan.
    pub(crate) fn tick(&mut self, now: Instant) -> Option<ReleaseOp> {
        self.out.drain(now);
        if self.stopped {
            return None;
        }
        if self.out.overflowed(now) && !self.out.only_overflow_marker() {
            let op = self.active.map(|a| release_op(a, None));
            self.end_active();
            self.out.clear_for_overflow();
            self.out
                .push(Captured::ForceLocal(ForceReason::Overflow), now);
            return op;
        }
        if let Some(a) = self.active {
            // An activation without EIS would swallow even the emergency
            // chord. Release without taking a remote lease and expose retry.
            if a.pending.is_some() && now.saturating_duration_since(a.since) >= ACTIVATION_TIMEOUT {
                self.fatal(now);
                return Some(release_op(a, None));
            }
        }
        if let (Some(a), Some(max)) = (self.active, self.ctl.watchdog()) {
            if now.saturating_duration_since(a.since) >= max {
                self.end_active();
                self.out
                    .push(Captured::ForceLocal(ForceReason::Watchdog), now);
                return Some(release_op(a, None));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{sync_channel, Receiver};
    use tetituts::ports::Chord;

    const LEFT_CTRL: u32 = 29;
    const LEFT_ALT: u32 = 56;
    const LEFT_SHIFT: u32 = 42;
    const KEY_ESC: u32 = 1;
    const KEY_A: u32 = 30;
    const BTN_LEFT: u32 = 0x110;

    fn bar(id: u32, x: i32, y1: i32, y2: i32) -> Barrier {
        Barrier {
            id,
            x1: x,
            y1,
            x2: x,
            y2,
        }
    }

    fn core(cap: usize) -> (Core, Receiver<Captured>) {
        let (tx, rx) = sync_channel(cap);
        (Core::new(tx), rx)
    }

    fn drain(rx: &Receiver<Captured>) -> Vec<Captured> {
        rx.try_iter().collect()
    }

    /// Core dengan satu penghalang (id 7, rev 3) dan aktivasi 42 sudah berjalan.
    fn active_core(cap: usize) -> (Core, Receiver<Captured>, Instant) {
        let (mut c, rx) = core(cap);
        let now = Instant::now();
        c.commit_barriers(3, &[bar(7, 1919, 0, 1079)]);
        c.emulating(now, 42);
        assert_eq!(
            c.activated(now, Some(42), Some((1919.4, 500.6)), Some(7)),
            None
        );
        (c, rx, now)
    }

    fn kinds(v: &[Captured]) -> Vec<&'static str> {
        v.iter()
            .map(|c| match c {
                Captured::Input {
                    input: Input::Down(_),
                    ..
                } => "down",
                Captured::Input {
                    input: Input::Up(_),
                    ..
                } => "up",
                Captured::Input {
                    input: Input::Motion { .. },
                    ..
                } => "motion",
                Captured::Input {
                    input: Input::Scroll { .. },
                    ..
                } => "scroll",
                Captured::Input { .. } => "input",
                Captured::Pointer { .. } => "pointer",
                Captured::Activated { .. } => "activated",
                Captured::Chord(_) => "chord",
                Captured::ForceLocal(_) => "force",
                Captured::Stopped(_) => "stopped",
            })
            .collect()
    }

    #[test]
    fn to_portal_validates() {
        let ok = to_portal(&[
            bar(1, 5, 0, 9),
            Barrier {
                id: 2,
                x1: 0,
                y1: 3,
                x2: 9,
                y2: 3,
            },
        ])
        .unwrap();
        assert_eq!(ok[0], (NonZeroU32::new(1).unwrap(), (5, 0, 5, 9)));
        assert!(to_portal(&[]).unwrap().is_empty());
        for bad in [
            vec![bar(0, 1, 0, 1)],
            vec![bar(1, 1, 0, 1), bar(1, 2, 0, 1)],
            vec![Barrier {
                id: 1,
                x1: 0,
                y1: 0,
                x2: 1,
                y2: 1,
            }],
        ] {
            assert_eq!(
                to_portal(&bad).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
        assert!(failed_barriers_error(&[3, 4])
            .to_string()
            .contains("[3, 4]"));
        // id terbesar tetap sah (identitas, tanpa overflow id+1)
        assert!(to_portal(&[bar(u32::MAX, 0, 0, 1)]).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn retained_edges_map_pending_activations_and_release_only_the_removed_edge() {
        let (mut c, rx) = core(8);
        let now = Instant::now();
        let left = bar(1, 0, 0, 899);
        let right = bar(2, 1440, 0, 899);
        let single = [Barrier { id: 1, ..right }];
        c.commit_barriers(1, &[left, right]);
        assert_eq!(
            c.activated(now, Some(11), Some((1440.0, 55.0)), Some(2)),
            None
        );
        assert_eq!(c.retain_activation(now, 2, &single), None);
        c.commit_barriers(2, &single);
        c.emulating(now, 11);
        assert_eq!(
            drain(&rx),
            [Captured::Activated {
                rev: 2,
                activation: 11,
                barrier: 1,
                x: 1440,
                y: 55
            }]
        );
        assert_eq!(c.retain_activation(now, 3, &[left, right]), None);
        c.commit_barriers(3, &[left, right]);
        assert_eq!(c.active().unwrap().barrier, 2);
        assert!(drain(&rx).is_empty());
        assert_eq!(
            c.retain_activation(now, 4, &[left]),
            Some(ReleaseOp {
                activation: Some(11),
                at: None
            })
        );
        c.commit_barriers(4, &[left]);
        assert_eq!(
            drain(&rx),
            [Captured::ForceLocal(ForceReason::CompositorReleased)]
        );
        assert!(c.active().is_none());
        c.deactivated(now, Some(11));
        assert!(drain(&rx).is_empty());
    }

    #[test]
    fn activated_reports_rev_barrier_and_rounded_position() {
        let (mut c, rx, _) = active_core(8);
        assert_eq!(
            drain(&rx),
            vec![Captured::Activated {
                rev: 3,
                activation: 42,
                barrier: 7,
                x: 1919,
                y: 501
            }]
        );
        assert_eq!(c.active().unwrap().id, 42);
        // aktivasi baru menggantikan yang lama
        c.activated(Instant::now(), Some(43), Some((0.0, 0.0)), Some(7));
        assert_eq!(c.active().unwrap().id, 43);
    }

    #[test]
    fn activated_without_position_uses_barrier_midpoint() {
        let (mut c, rx) = core(4);
        c.commit_barriers(1, &[bar(9, 100, 0, 199)]);
        c.emulating(Instant::now(), 1);
        c.activated(Instant::now(), Some(1), None, Some(9));
        assert_eq!(
            drain(&rx),
            vec![Captured::Activated {
                rev: 1,
                activation: 1,
                barrier: 9,
                x: 100,
                y: 99
            }]
        );
    }

    #[test]
    fn waits_for_matching_eis_start_and_ignores_duplicate_or_late_devices() {
        let (mut c, rx) = core(12);
        let now = Instant::now();
        c.commit_barriers(15, &[bar(7, 1440, 0, 899)]);
        c.activated(now, Some(35), Some((1454.0, 400.0)), Some(7));
        c.emulating(now, 34);
        c.motion(now, 20.0, 1.0);
        assert!(c.check_suppress().is_err());
        assert!(drain(&rx).is_empty());
        c.emulating(now, 35);
        c.emulating(now, 35);
        c.check_suppress().unwrap();
        c.motion(now, 5.0, 0.0);
        assert_eq!(kinds(&drain(&rx)), ["activated", "motion"]);
        c.plan_release(None, None).unwrap();
        c.activated(now, Some(36), None, Some(7));
        c.deactivated(now, Some(36));
        c.emulating(now, 36);
        assert!(!c.live());
        assert!(!drain(&rx)
            .iter()
            .any(|e| matches!(e, Captured::Activated { .. })));
    }

    #[test]
    fn repeated_activation_preserves_keys_and_replacement_releases_before_handoff() {
        let (mut c, rx, now) = active_core(12);
        drain(&rx);
        c.key(now, KEY_A, true);
        c.activated(now, Some(42), None, Some(7));
        assert!(c.any_held());
        assert!(c.live());
        drain(&rx);
        c.emulating(now, 43);
        c.activated(now, Some(43), None, Some(7));
        c.deactivated(now, Some(42));
        assert!(c.live());
        assert!(!c.any_held());
        assert!(matches!(
            drain(&rx).as_slice(),
            [
                Captured::ForceLocal(ForceReason::CompositorReleased),
                Captured::Activated { activation: 43, .. }
            ]
        ));
    }

    #[test]
    fn stale_eis_start_cannot_confirm_a_new_portal_activation() {
        for reason in ["disabled", "deactivated", "expired", "barriers"] {
            let (mut c, rx) = core(8);
            let mut now = Instant::now();
            c.commit_barriers(1, &[bar(7, 100, 0, 199)]);
            c.emulating(now, 42);
            match reason {
                "disabled" => c.disabled(now),
                "deactivated" => c.deactivated(now, Some(42)),
                "barriers" => {
                    c.clear_barriers();
                    c.commit_barriers(2, &[bar(7, 100, 0, 199)]);
                }
                _ => now += ACTIVATION_TIMEOUT,
            }
            c.activated(now, Some(42), None, Some(7));
            assert!(!c.live(), "{reason}");
            assert!(drain(&rx).is_empty());
            c.emulating(now, 42);
            assert!(c.live());
        }
    }

    #[test]
    fn portal_hit_without_an_eis_stream_cannot_trap_the_pointer_or_request_control() {
        let (mut c, rx) = core(8);
        let now = Instant::now();
        c.commit_barriers(42, &[bar(7, 1440, 0, 899)]);
        c.emulating(now, 93);
        c.activated(now, Some(94), None, Some(7));
        assert!(c.tick(now + Duration::from_millis(999)).is_none());
        c.emulating(now + ACTIVATION_TIMEOUT, 94);
        assert!(!c.live());
        let op = c.tick(now + Duration::from_secs(1)).unwrap();
        assert_eq!(op.activation, Some(94));
        assert_eq!(op.at, None);
        c.emulating(now, 94);
        assert!(c.active().is_none());
        assert_eq!(drain(&rx), [Captured::Stopped(StopReason::Fatal)]);
    }

    #[test]
    fn unknown_or_unconfigured_activation_is_rejected_and_released() {
        let (mut c, rx) = core(4);
        let now = Instant::now();
        // tanpa penghalang terpasang
        let op = c
            .activated(now, Some(5), Some((1.0, 2.0)), Some(7))
            .unwrap();
        assert_eq!(
            op,
            ReleaseOp {
                activation: Some(5),
                at: Some((1.0, 2.0))
            }
        );
        c.commit_barriers(1, &[bar(7, 0, 0, 9)]);
        // penghalang tak dikenal / bukan dari penghalang
        assert!(c.activated(now, Some(6), None, Some(8)).is_some());
        assert!(c.activated(now, Some(6), None, None).is_some());
        assert!(c.active().is_none());
        assert!(drain(&rx).is_empty());
        // pembatalan penghalang (ZonesChanged gagal) membuat aktivasi ditolak lagi
        c.clear_barriers();
        assert!(c.activated(now, Some(7), None, Some(7)).is_some());
        assert!(c.installed().is_none());
    }

    #[test]
    fn release_ignores_old_activation_and_is_idempotent() {
        let (mut c, _rx, _) = active_core(8);
        assert!(c.plan_release(Some(41), None).is_none());
        assert!(c
            .plan_release(Some(u64::from(u32::MAX) + 43), None)
            .is_none());
        assert!(c.active().is_some());
        let (_, op) = c.plan_release(Some(42), Some((10, 20))).unwrap();
        assert_eq!(
            op,
            ReleaseOp {
                activation: Some(42),
                at: Some((10.0, 20.0))
            }
        );
        assert!(c.active().is_none());
        assert!(c.plan_release(None, None).is_none()); // sudah lepas: Ok tanpa efek
    }

    #[test]
    fn release_none_matches_current_and_restore_rolls_back() {
        let (mut c, _rx, _) = active_core(8);
        let (a, _) = c.plan_release(None, None).unwrap();
        c.restore(a);
        assert_eq!(c.active(), Some(a));
        // restore tidak menimpa aktivasi baru
        let (a, _) = c.plan_release(None, None).unwrap();
        c.activated(Instant::now(), Some(50), None, Some(7));
        c.restore(a);
        assert_eq!(c.active().unwrap().id, 50);
    }

    #[test]
    fn suppress_only_while_active() {
        let (mut c, _rx) = core(4);
        assert_eq!(
            c.check_suppress().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        c.commit_barriers(1, &[bar(7, 0, 0, 9)]);
        c.emulating(Instant::now(), 1);
        c.activated(Instant::now(), Some(1), None, Some(7));
        c.check_suppress().unwrap();
    }

    #[test]
    fn compositor_deactivation_forces_local_and_stale_one_is_ignored() {
        let (mut c, rx, now) = active_core(8);
        drain(&rx);
        c.deactivated(now, Some(41)); // lama: abaikan
        assert!(c.active().is_some());
        assert!(drain(&rx).is_empty());
        c.deactivated(now, Some(42));
        assert_eq!(
            drain(&rx),
            vec![Captured::ForceLocal(ForceReason::CompositorReleased)]
        );
        assert!(c.active().is_none());
        // setelah release sendiri, Deactivated susulan dari portal tidak melapor
        c.activated(now, Some(44), None, Some(7));
        drain(&rx);
        c.plan_release(None, None).unwrap();
        c.deactivated(now, Some(44));
        assert!(drain(&rx).is_empty());
    }

    #[test]
    fn disabled_forces_local_only_when_active() {
        let (mut c, rx, now) = active_core(8);
        drain(&rx);
        c.disabled(now);
        assert_eq!(
            drain(&rx),
            vec![Captured::ForceLocal(ForceReason::CompositorReleased)]
        );
        c.disabled(now);
        assert!(drain(&rx).is_empty());
    }

    #[test]
    fn closed_stops_once_and_silences_everything() {
        let (mut c, rx, now) = active_core(8);
        drain(&rx);
        c.closed(now);
        c.fatal(now);
        c.motion(now, 5.0, 5.0);
        assert_eq!(
            drain(&rx),
            vec![Captured::Stopped(StopReason::PermissionLost)]
        );
        assert!(c.active().is_none());
        let (mut c, rx) = core(4);
        c.fatal(Instant::now());
        assert_eq!(drain(&rx), vec![Captured::Stopped(StopReason::Fatal)]);
    }

    #[test]
    fn begin_stop_emits_nothing() {
        let (mut c, rx, now) = active_core(8);
        drain(&rx);
        c.begin_stop();
        c.fatal(now);
        c.closed(now);
        assert!(drain(&rx).is_empty());
    }

    #[test]
    fn events_before_activation_are_dropped() {
        let (mut c, rx) = core(8);
        let now = Instant::now();
        c.motion(now, 3.0, 0.0);
        c.button(now, BTN_LEFT, true);
        assert!(c.key(now, KEY_A, true).is_none());
        c.scroll_discrete(120, 0);
        c.frame(now);
        assert!(drain(&rx).is_empty());
        assert!(!c.any_held());
    }

    #[test]
    fn motion_carries_fraction_and_resets_on_activation_end() {
        let (mut c, rx, now) = active_core(16);
        drain(&rx);
        c.motion(now, 0.4, -0.4);
        assert!(drain(&rx).is_empty());
        c.motion(now, 0.4, -0.4);
        assert!(drain(&rx).is_empty());
        c.motion(now, 0.4, -0.4); // 1.2 -> 1, sisa 0.2
        match drain(&rx)[0] {
            Captured::Input {
                input: Input::Motion { dx, dy },
                ..
            } => assert_eq!((dx, dy), (1, -1)),
            ref o => panic!("{o:?}"),
        }
        c.motion(now, f32::NAN, 1.0);
        assert!(drain(&rx).is_empty());
        c.plan_release(None, None).unwrap();
        c.activated(now, Some(1), None, Some(7));
        c.emulating(now, 1);
        drain(&rx);
        c.motion(now, 0.9, 0.0); // sisa lama tidak bocor
        assert!(drain(&rx).is_empty());
    }

    #[test]
    fn buttons_keys_and_held_tracking() {
        let (mut c, rx, now) = active_core(16);
        drain(&rx);
        assert!(!c.any_held());
        c.button(now, BTN_LEFT, true);
        assert!(c.any_held());
        assert!(c.key(now, KEY_A, true).is_none());
        c.button(now, BTN_LEFT, false);
        assert!(c.any_held());
        c.key(now, KEY_A, false);
        assert!(!c.any_held());
        let got = drain(&rx);
        assert_eq!(kinds(&got), ["down", "down", "up", "up"]);
        assert!(matches!(
            got[0],
            Captured::Input {
                input: Input::Down(Control::Button(1)),
                ..
            }
        ));
        assert!(matches!(
            got[1],
            Captured::Input {
                input: Input::Down(Control::Key(0x04)),
                ..
            }
        ));
        for (button, code) in [(4, 0x113), (5, 0x114)] {
            c.button(now, code, true);
            c.button(now, code, false);
            let events = drain(&rx);
            assert!(matches!(events.as_slice(),[
                Captured::Input{input:Input::Down(Control::Button(d)),..},
                Captured::Input{input:Input::Up(Control::Button(u)),..},
            ] if *d == button && *u == button));
        }
        // tak terpetakan: dilewati dan dihitung
        c.button(now, 0x115, true);
        c.key(now, 0x2FF, true);
        assert_eq!(c.unmapped(), 2);
        assert!(drain(&rx).is_empty());
        // deaktivasi mereset
        c.key(now, KEY_A, true);
        assert!(c.any_held());
        c.deactivated(now, None);
        assert!(!c.any_held());
    }

    fn press_default_mods(c: &mut Core, now: Instant) {
        for k in [LEFT_CTRL, LEFT_ALT, LEFT_SHIFT] {
            assert!(c.key(now, k, true).is_none());
        }
    }

    #[test]
    fn chord_in_active_returns_local_and_swallows_the_key() {
        let (mut c, rx, now) = active_core(16);
        drain(&rx);
        press_default_mods(&mut c, now);
        let op = c.key(now, KEY_ESC, true).expect("chord cocok");
        assert_eq!(
            op,
            ReleaseOp {
                activation: Some(42),
                at: None
            }
        );
        assert!(c.active().is_none());
        // Esc tidak pernah terkirim; setelah itu event sisa (repeat/Up) dibuang
        assert!(c.key(now, KEY_ESC, true).is_none());
        assert!(c.key(now, KEY_ESC, false).is_none());
        let got = drain(&rx);
        assert_eq!(kinds(&got), ["down", "down", "down", "chord"]);
        assert_eq!(got[3], Captured::Chord(ChordAction::ReturnLocal));
    }

    #[test]
    fn chord_needs_exact_modifiers_and_respects_set_chord() {
        let (mut c, rx, now) = active_core(16);
        drain(&rx);
        // Ctrl+Alt saja (kurang Shift) -> Esc lewat sebagai tuts biasa
        c.key(now, LEFT_CTRL, true);
        c.key(now, LEFT_ALT, true);
        assert!(c.key(now, KEY_ESC, true).is_none());
        assert!(c.active().is_some());
        // chord baru Ctrl+Alt+KeyA
        c.ctl()
            .set_chord(&Chord {
                ctrl: true,
                alt: true,
                shift: false,
                meta: false,
                key: "KeyA".into(),
            })
            .unwrap();
        assert!(c.key(now, KEY_A, true).is_some());
        // sisi kanan setara kiri (RightCtrl = 97 -> 0xE4)
        let (mut c, _rx, now) = active_core(16);
        c.key(now, 97, true);
        c.key(now, 100, true); // RightAlt 0xE6
        c.key(now, 54, true); // RightShift 0xE5
        assert!(c.key(now, KEY_ESC, true).is_some());
    }

    #[test]
    fn scroll_discrete_wins_over_delta_in_same_frame() {
        let (mut c, rx, now) = active_core(16);
        drain(&rx);
        c.scroll_delta(0.0, 15.0);
        c.scroll_discrete(0, 120);
        c.frame(now);
        match drain(&rx)[0] {
            Captured::Input {
                input: Input::Scroll { dx, dy },
                ..
            } => assert_eq!((dx, dy), (0, -120)),
            ref o => panic!("{o:?}"),
        }
        c.frame(now); // frame kosong: tak ada event
        assert!(drain(&rx).is_empty());
    }

    #[test]
    fn scroll_continuous_accumulates_and_stop_discards_remainder() {
        let (mut c, rx, now) = active_core(16);
        drain(&rx);
        // 15 px = 1 takik = 120 unit; 4 px ~ 32 unit per frame
        c.scroll_delta(0.0, 4.0);
        c.frame(now);
        c.scroll_stop();
        c.scroll_delta(0.0, 4.0);
        c.frame(now);
        let got = drain(&rx);
        assert_eq!(got.len(), 2);
        for g in got {
            match g {
                Captured::Input {
                    input: Input::Scroll { dx, dy },
                    ..
                } => assert_eq!((dx, dy), (0, -32)),
                o => panic!("{o:?}"),
            }
        }
    }

    #[test]
    fn full_queue_coalesces_motion_and_keeps_order() {
        let (mut c, rx, now) = active_core(1); // isi: Activated memenuhi kapasitas 1
        c.motion(now, 1.0, 0.0); // penuh -> backlog
        c.motion(now, 2.0, 0.0); // digabung
        c.button(now, BTN_LEFT, true);
        c.motion(now, 4.0, 0.0);
        let mut all = drain(&rx);
        for _ in 0..8 {
            c.tick(now);
            all.extend(drain(&rx));
        }
        assert_eq!(kinds(&all), ["activated", "motion", "down", "motion"]);
        match all[1] {
            Captured::Input {
                input: Input::Motion { dx, .. },
                ..
            } => assert_eq!(dx, 3),
            ref o => panic!("{o:?}"),
        }
    }

    #[test]
    fn stuck_queue_overflows_after_threshold_and_reports_once() {
        let (mut c, rx, now) = active_core(1);
        c.motion(now, 1.0, 0.0);
        c.button(now, BTN_LEFT, true); // backlog esensial menunggu
        assert!(c.tick(now + Duration::from_millis(100)).is_none());
        assert!(c.active().is_some());
        let op = c
            .tick(now + Duration::from_millis(300))
            .expect("turun ke Observe");
        assert_eq!(op.activation, Some(42));
        assert!(c.active().is_none());
        // engine pulih menguras: hanya Activated lalu ForceLocal(Overflow); Down dibuang
        let t = now + Duration::from_millis(310);
        let mut all = drain(&rx);
        for _ in 0..4 {
            assert!(c.tick(t).is_none());
            all.extend(drain(&rx));
        }
        assert_eq!(
            all,
            vec![
                Captured::Activated {
                    rev: 3,
                    activation: 42,
                    barrier: 7,
                    x: 1919,
                    y: 501
                },
                Captured::ForceLocal(ForceReason::Overflow)
            ]
        );
        // tanda macet yang sama tidak diulang sambil tetap macet
        let (mut c, _rx, now) = active_core(1);
        c.motion(now, 1.0, 0.0);
        c.button(now, BTN_LEFT, true);
        assert!(c.tick(now + Duration::from_millis(300)).is_some());
        for ms in [600, 900, 1200] {
            assert!(c.tick(now + Duration::from_millis(ms)).is_none());
        }
    }

    #[test]
    fn progress_resets_overflow_clock() {
        let (mut c, rx, now) = active_core(1);
        c.motion(now, 1.0, 0.0);
        let mut t = now;
        for _ in 0..10 {
            t += Duration::from_millis(200); // engine menguras pelan tapi maju
            let _ = drain(&rx);
            c.motion(t, 1.0, 0.0);
            assert!(c.tick(t).is_none(), "tidak macet");
        }
        assert!(c.active().is_some());
    }

    #[test]
    fn dropped_receiver_marks_dead() {
        let (mut c, rx, now) = active_core(4);
        drop(rx);
        c.motion(now, 1.0, 0.0);
        c.button(now, BTN_LEFT, true);
        assert!(c.is_dead());
    }

    #[test]
    fn watchdog_forces_local_after_max_and_none_disables() {
        let (mut c, rx, now) = active_core(16);
        drain(&rx);
        assert!(c.tick(now + Duration::from_secs(3600)).is_none());
        c.ctl().set_watchdog(Some(Duration::from_secs(5))).unwrap();
        assert!(c.tick(now + Duration::from_secs(4)).is_none());
        let op = c.tick(now + Duration::from_secs(5)).unwrap();
        assert_eq!(op.activation, Some(42));
        assert_eq!(
            drain(&rx),
            vec![Captured::ForceLocal(ForceReason::Watchdog)]
        );
        assert!(c.active().is_none());
        assert!(c.tick(now + Duration::from_secs(60)).is_none());
    }

    #[test]
    fn missing_activation_id_releases_without_id() {
        let (mut c, rx) = core(4);
        c.commit_barriers(1, &[bar(7, 0, 0, 9)]);
        c.activated(Instant::now(), None, None, Some(7));
        assert_eq!(kinds(&drain(&rx)), ["activated"]);
        let (_, op) = c.plan_release(None, None).unwrap();
        assert_eq!(op.activation, None);
    }

    #[test]
    fn mailbox_wakes_orders_and_closes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        struct W(AtomicUsize);
        impl std::task::Wake for W {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let w = Arc::new(W(AtomicUsize::new(0)));
        let waker = Waker::from(w.clone());
        let mut cx = Context::from_waker(&waker);
        let m = Mailbox::new();
        assert!(m.poll_recv(&mut cx).is_pending());
        m.send(1).unwrap();
        assert_eq!(w.0.load(Ordering::SeqCst), 1);
        m.send(2).unwrap();
        assert_eq!(m.poll_recv(&mut cx), Poll::Ready(Some(1)));
        assert_eq!(m.poll_recv(&mut cx), Poll::Ready(Some(2)));
        assert!(m.poll_recv(&mut cx).is_pending());
        m.close();
        assert_eq!(w.0.load(Ordering::SeqCst), 2);
        assert_eq!(m.send(3), Err(3));
        assert_eq!(m.poll_recv(&mut cx), Poll::Ready(None));
    }
}
