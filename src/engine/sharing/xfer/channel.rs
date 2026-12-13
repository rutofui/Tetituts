//! Connect, bind and park data channels, then drive send, receive or relay workers.

use super::jobs::Job;
use super::workers::{cancelled, manifest_of};
use super::{Kind, Parked, Start, XferPart, MAX_BINDS, MAX_PARKED_PER_PEER, MAX_PARKED_TOTAL};
use crate::engine::api::{HookCtx, JobTx};
use crate::link::ControlBinding;
use crate::proto::{DeviceId, OfferId, RouteClass};
use crate::transfer_channel;
use crate::transfer_manifest::{EntryKind, ValidatedManifest};
use crate::transfer_mgr::{DataFailure, DataReject, JobFlags, PROGRESS_INTERVAL};
use crate::transport::{Connection, ShutdownHandle};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// `authorize` pekerja: pembatalan mgr (batal/cabut izin/kedaluwarsa) dan umur sesi.
fn authorizer(
    bindings: Vec<ControlBinding>,
    flags: JobFlags,
) -> impl FnMut() -> io::Result<()> + Send + 'static {
    move || {
        if flags.is_cancelled() {
            Err(cancelled())
        } else if bindings.iter().any(|b| !b.is_alive()) {
            Err(io::ErrorKind::BrokenPipe.into())
        } else {
            Ok(())
        }
    }
}

/// tidur sebesar `wait` dalam irisan kecil agar pembatalan tetap cepat.
fn pace_sleep(wait: Duration, flags: &JobFlags) -> io::Result<()> {
    let end = Instant::now() + wait;
    loop {
        if flags.is_cancelled() {
            return Err(cancelled());
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

/// Byte berkas yang sudah dilewati menurut `resume` (`None` = semuanya).
fn bytes_before(m: &ValidatedManifest, resume: Option<(u32, u64)>) -> u64 {
    let Some((idx, off)) = resume else {
        return m.total_file_bytes();
    };
    let before: u64 = m
        .entries()
        .iter()
        .take(idx as usize)
        .filter(|e| e.kind == EntryKind::File)
        .map(|e| e.size)
        .sum();
    before + off
}

/// Penghitung kemajuan terima: mengikuti pemotongan chunk pengirim persis
/// (`PAYLOAD_LIMIT`, urutan manifest), satu langkah per frame.
pub(super) struct Cursor {
    sizes: Vec<(u64, bool)>,
    idx: usize,
    off: u64,
    done: u64,
    stepped: u64,
}

impl Cursor {
    pub(super) fn new(m: &ValidatedManifest, start: Option<(u32, u64)>) -> Self {
        let sizes: Vec<(u64, bool)> = m
            .entries()
            .iter()
            .map(|e| (e.size, e.kind == EntryKind::File && e.size > 0))
            .collect();
        let (idx, off) = match start {
            Some((i, o)) => (i as usize, o),
            None => (sizes.len(), 0),
        };
        Cursor {
            done: bytes_before(m, start),
            sizes,
            idx,
            off,
            stepped: 0,
        }
    }

    pub(super) fn step_to(&mut self, frames: u64) -> u64 {
        while self.stepped < frames {
            self.stepped += 1;
            let Some(&(size, _)) = self.sizes.get(self.idx) else {
                break;
            };
            let n = (size - self.off).min(transfer_channel::PAYLOAD_LIMIT as u64);
            self.done += n;
            self.off += n;
            if self.off >= size {
                self.off = 0;
                self.idx = (self.idx + 1..self.sizes.len())
                    .find(|&i| self.sizes[i].1)
                    .unwrap_or(self.sizes.len());
            }
        }
        self.done
    }
}

impl XferPart {
    /// Jalankan langkah berikut jalur data tawaran: dial (bila pembuka), ambil dari
    /// parkir, atau mulai pekerja bila semua prasyarat ada.
    pub(super) fn drive(&mut self, cx: &mut HookCtx<'_>, offer: OfferId) {
        let (kind, peer, peer2) = match self.meta.get(&offer) {
            Some(m) => (m.kind, m.peer, m.peer2),
            None => return,
        };
        let Some(run) = self.run.get(&offer) else {
            return;
        };
        let (Some(start), false) = (run.start.clone(), run.worker) else {
            return;
        };
        let ready = match kind {
            Kind::Out | Kind::Relay => run.answered,
            Kind::In => run.answered && run.receiver.is_some(),
        };
        if !ready {
            return;
        }
        let legs: Vec<(usize, DeviceId)> = match (kind, peer2) {
            (Kind::Relay, Some(p2)) => vec![(0, peer), (1, p2)],
            _ => vec![(0, peer)],
        };
        for &(leg, p) in &legs {
            let have = self.run[&offer].legs[leg].conn.is_some();
            let dialing = self.run[&offer].legs[leg].dialing;
            if have || dialing {
                continue;
            }
            if let Some(k) = self.take_parked(offer, p) {
                self.ev("unparked");
                if let Some(r) = self.run.get_mut(&offer) {
                    r.legs[leg].conn = Some(k.conn);
                }
            } else if cx.data_dialer(p).is_some() {
                self.spawn_dial(cx, offer, p, leg, &start);
            }
            // Selain itu: sisi ini penerima koneksi; tunggu `on_data_connection`.
        }
        let all = legs
            .iter()
            .all(|&(leg, _)| self.run[&offer].legs[leg].conn.is_some());
        if all {
            match kind {
                Kind::Out => self.spawn_send(cx, offer, &start),
                Kind::In => self.spawn_receive(cx, offer, &start),
                Kind::Relay => self.spawn_relay(cx, offer, &start),
            }
        }
    }

    /// Lepas parkir: HARUS cocok `(offer, peer)` (kait.md M-2 #8); offer relay yang
    /// sama punya satu koneksi per kaki.
    pub(super) fn take_parked(&mut self, offer: OfferId, peer: DeviceId) -> Option<Parked> {
        let pos = self
            .parked
            .iter()
            .position(|k| k.offer == offer && k.peer == peer)?;
        Some(self.parked.remove(pos))
    }

    fn spawn_dial(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        leg: usize,
        start: &Start,
    ) {
        let (Some(dialer), Some(b)) = (cx.data_dialer(peer), cx.binding(peer)) else {
            return;
        };
        let (gen, attempt, flags) = (b.generation(), start.attempt, start.flags.clone());
        if let Some(r) = self.run.get_mut(&offer) {
            r.legs[leg].dialing = true;
        }
        cx.spawn(
            "xfer-dial",
            Box::new(move |tx| {
                // N-2: batal dicek tepat sebelum dial.
                let res = if flags.is_cancelled() {
                    Err(cancelled())
                } else {
                    dialer.open(offer)
                };
                tx.send(Box::new(Job::Dialed {
                    offer,
                    peer,
                    gen,
                    attempt,
                    res,
                }));
            }),
        );
    }

    fn take_conn(&mut self, offer: OfferId, leg: usize) -> Option<(Connection, ShutdownHandle)> {
        let run = self.run.get_mut(&offer)?;
        let conn = run.legs[leg].conn.take()?;
        match conn.shutdown_handle() {
            Ok(h) => Some((conn, h)),
            Err(_) => None,
        }
    }

    pub(super) fn fail(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        attempt: u64,
        f: DataFailure,
    ) {
        let eff = self.mgr.data_failed(cx.now(), offer, attempt, f);
        self.run(cx, eff);
    }

    fn spawn_send(&mut self, cx: &mut HookCtx<'_>, offer: OfferId, start: &Start) {
        let peer = self.meta[&offer].peer;
        let run = &self.run[&offer];
        let (Some(manifest), Some(source), Some(binding)) =
            (run.manifest.clone(), run.source.clone(), cx.binding(peer))
        else {
            self.ev("send_not_ready");
            self.fail(cx, offer, start.attempt, DataFailure::Fatal("io".into()));
            return;
        };
        let Some((conn, handle)) = self.take_conn(offer, 0) else {
            self.fail(cx, offer, start.attempt, DataFailure::Disconnected);
            return;
        };
        let gen = binding.generation();
        let run = self.run.get_mut(&offer).expect("ada");
        run.handles.push(handle);
        run.worker = true;
        let (flags, attempt, resume) = (start.flags.clone(), start.attempt, start.resume);
        let base = bytes_before(&manifest, resume);
        let bucket = self.bucket(peer);
        let auth = authorizer(vec![binding], flags.clone());
        cx.spawn(
            "xfer-send",
            Box::new(move |tx| {
                let mut report = Reporter::new(tx.clone(), offer, peer, gen, attempt);
                let mut sent = 0u64;
                let res = transfer_channel::send_with(
                    conn,
                    &manifest,
                    |i, _| source.open(i),
                    transfer_channel::resume_from_wire(resume),
                    auth,
                    |n| {
                        let wait = bucket.lock().unwrap_or_else(|e| e.into_inner()).reserve(
                            Instant::now(),
                            n as u64,
                            flags.is_throttled(),
                        );
                        pace_sleep(wait, &flags)?;
                        sent += n as u64;
                        report.at(base + sent);
                        Ok(())
                    },
                );
                tx.send(Box::new(Job::Sent {
                    offer,
                    peer,
                    gen,
                    attempt,
                    res,
                }));
            }),
        );
    }

    fn spawn_receive(&mut self, cx: &mut HookCtx<'_>, offer: OfferId, start: &Start) {
        let peer = self.meta[&offer].peer;
        let Some(binding) = cx.binding(peer) else {
            self.ev("receive_no_session");
            return;
        };
        let Some((conn, handle)) = self.take_conn(offer, 0) else {
            self.fail(cx, offer, start.attempt, DataFailure::Disconnected);
            return;
        };
        let run = self.run.get_mut(&offer).expect("ada");
        let Some(mut receiver) = run.receiver.take() else {
            return;
        };
        run.handles.push(handle);
        run.worker = true;
        let gen = binding.generation();
        let (flags, attempt) = (start.flags.clone(), start.attempt);
        let pos = transfer_channel::resume_to_wire(receiver.position());
        let cursor = run.manifest.as_ref().map(|m| Cursor::new(m, pos));
        let mut auth = authorizer(vec![binding], flags);
        cx.spawn(
            "xfer-receive",
            Box::new(move |tx| {
                let mut report = Reporter::new(tx.clone(), offer, peer, gen, attempt);
                let (mut calls, mut cursor) = (0u64, cursor);
                let res = transfer_channel::receive(conn, &mut receiver, || {
                    // `receive` memanggil authorize dua kali per frame (sebelum baca dan
                    // sesudah baca): setengahnya = frame yang sudah tiba.
                    calls += 1;
                    if let Some(c) = cursor.as_mut() {
                        let done = c.step_to(calls / 2);
                        report.at(done);
                    }
                    auth()
                });
                tx.send(Box::new(Job::Received {
                    offer,
                    peer,
                    gen,
                    attempt,
                    receiver,
                    res,
                }));
            }),
        );
    }

    fn spawn_relay(&mut self, cx: &mut HookCtx<'_>, offer: OfferId, start: &Start) {
        let (peer, to, entries) = {
            let m = &self.meta[&offer];
            (m.peer, m.peer2, m.entries.clone())
        };
        let (Some(to), Some(entries)) = (to, entries) else {
            return;
        };
        let (Some(b1), Some(b2)) = (cx.binding(peer), cx.binding(to)) else {
            self.ev("relay_no_session");
            return;
        };
        let Ok(manifest) = manifest_of(&entries) else {
            self.fail(
                cx,
                offer,
                start.attempt,
                DataFailure::Fatal("invalid_manifest".into()),
            );
            return;
        };
        let (Some((from_conn, h1)), Some((to_conn, h2))) =
            (self.take_conn(offer, 0), self.take_conn(offer, 1))
        else {
            self.fail(cx, offer, start.attempt, DataFailure::Disconnected);
            return;
        };
        let run = self.run.get_mut(&offer).expect("ada");
        run.handles.extend([h1, h2]);
        run.worker = true;
        let gen = b1.generation();
        let (flags, attempt, resume) = (start.flags.clone(), start.attempt, start.resume);
        let base = bytes_before(&manifest, resume);
        let bucket = self.bucket(to);
        let auth = authorizer(vec![b1, b2], flags.clone());
        cx.spawn(
            "xfer-relay",
            Box::new(move |tx| {
                let mut report = Reporter::new(tx.clone(), offer, peer, gen, attempt);
                let mut moved = 0u64;
                let res = transfer_channel::relay_with(
                    from_conn,
                    to_conn,
                    &manifest,
                    transfer_channel::resume_from_wire(resume),
                    auth,
                    |n| {
                        // lease kaki penerima (`to`) menentukan `is_throttled`.
                        let wait = bucket.lock().unwrap_or_else(|e| e.into_inner()).reserve(
                            Instant::now(),
                            n as u64,
                            flags.is_throttled(),
                        );
                        pace_sleep(wait, &flags)?;
                        moved += n as u64;
                        report.at(base + moved);
                        Ok(())
                    },
                );
                tx.send(Box::new(Job::Relayed {
                    offer,
                    peer,
                    gen,
                    attempt,
                    res,
                }));
            }),
        );
    }

    /// Koneksi data masuk dari `peer` (kewajiban M-2, kait.md). Gagal validasi ->
    /// `conn` dijatuhkan (ditutup), tidak diparkir, tidak diikat.
    pub fn on_data_connection(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        offer: OfferId,
        conn: Connection,
    ) {
        // Arah D-13: koneksi masuk sah hanya bila sisi ini BUKAN pembuka untuk `peer`.
        if cx.data_dialer(peer).is_some() {
            self.ev("reject_direction");
            return;
        }
        let Some(binding) = cx.binding(peer) else {
            self.ev("reject_no_session");
            return;
        };
        match self.meta.get(&offer) {
            None => {
                self.ev("reject_unknown");
                return;
            }
            Some(m) if !m.involves(peer) => {
                self.ev("reject_owner");
                return;
            }
            Some(m) => {
                // generasi saat tawaran terakhir dikonfirmasi di sesi (`m.gen`:
                // `remember`, kirim ulang `TransferOffer`, `StartX`; `session` tidak
                // menyamakannya). Koneksi untuk tawaran yang sudah dikirim ulang di sesi
                // baru sah walau `StartSend` baru belum ada (ikat-lalu-parkir, D-13).
                let leg = m.leg(peer).unwrap_or(0);
                let want = m.gen[leg];
                if want != binding.generation() {
                    self.ev("reject_stale");
                    return;
                }
            }
        }
        // B-2(b): batas bind serentak milik kait; penuh -> tutup, tawaran TIDAK terpakai
        // (dicek sebelum klaim).
        if self.binds >= MAX_BINDS {
            self.ev("bind_full");
            return;
        }
        match self.mgr.claim_data_connection(cx.now(), peer, offer) {
            Ok(_role) => {}
            Err(DataReject::Unknown) => {
                self.ev("reject_unknown");
                return;
            }
            Err(DataReject::BadState) => {
                self.ev("reject_state");
                return;
            }
            Err(DataReject::AlreadyClaimed) => {
                self.ev("reject_reused");
                return;
            }
            Err(DataReject::Expired) => {
                self.ev("reject_expired");
                return;
            }
        }
        let gen = binding.generation();
        let io_timeout = crate::routes::params(
            cx.route_class(peer).unwrap_or(RouteClass::Fast),
            &self.limits,
        )
        .data_io_timeout;
        let cancel = self.cancel_flag(offer);
        let mut conn = conn;
        self.binds += 1;
        self.ev("bind_start");
        cx.spawn(
            "xfer-bind",
            Box::new(move |tx| {
                // N-2: batal dicek tepat sebelum bind. Pekerja SELALU mengirim `Bound`
                // (juga saat gagal): itulah yang menurunkan penghitung `binds`.
                let res = if cancel.as_ref().is_some_and(|c| c.load(Ordering::SeqCst)) {
                    Err(cancelled())
                } else {
                    conn.bind_data_with(&binding, offer)
                        .map_err(|e| io::Error::other(e.to_string()))
                        // setelah terikat, tenggat per frame = kelas rute.
                        .and_then(|()| conn.set_io_timeout(io_timeout))
                        .map(|()| conn)
                };
                tx.send(Box::new(Job::Bound {
                    offer,
                    peer,
                    gen,
                    res,
                }));
            }),
        );
    }

    pub(super) fn cancel_flag(&self, offer: OfferId) -> Option<Arc<AtomicBool>> {
        let run = self.run.get(&offer)?;
        run.start
            .as_ref()
            .map(|s| s.flags.cancel.clone())
            .or_else(|| run.cancel0.clone())
    }

    pub(super) fn park(
        &mut self,
        cx: &HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        conn: Connection,
    ) {
        let of_peer = self.parked.iter().filter(|p| p.peer == peer).count();
        if of_peer < MAX_PARKED_PER_PEER && self.parked.len() < MAX_PARKED_TOTAL {
            self.parked.push(Parked {
                offer,
                peer,
                conn,
                since: cx.now(),
            });
            self.ev("parked");
        } else {
            self.ev("park_full_dropped");
        }
    }
}

/// Laporan progres pekerja ke `on_job` (<= 4 Hz).
struct Reporter {
    tx: JobTx,
    offer: OfferId,
    peer: DeviceId,
    gen: u64,
    attempt: u64,
    last: Option<Instant>,
}

impl Reporter {
    fn new(tx: JobTx, offer: OfferId, peer: DeviceId, gen: u64, attempt: u64) -> Self {
        Reporter {
            tx,
            offer,
            peer,
            gen,
            attempt,
            last: None,
        }
    }

    fn at(&mut self, done: u64) {
        let now = Instant::now();
        if self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) < PROGRESS_INTERVAL)
        {
            return;
        }
        self.last = Some(now);
        self.tx.send(Box::new(Job::Progress {
            offer: self.offer,
            peer: self.peer,
            gen: self.gen,
            attempt: self.attempt,
            done,
        }));
    }
}
