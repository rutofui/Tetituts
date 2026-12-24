//! Connect, bind and park data channels, then drive send, receive or relay workers.

use super::jobs::Job;
use super::workers::{cancelled, manifest_of};
use super::{Kind, Parked, Start, XferPart, MAX_BINDS, MAX_PARKED_PER_PEER, MAX_PARKED_TOTAL};
use crate::engine::api::{HookCtx, JobTx};
use crate::link::ControlBinding;
use crate::proto::{DeviceId, OfferId, RouteClass};
use crate::transfer_channel::{self, TransferLink};
use crate::transfer_manifest::{EntryKind, ValidatedManifest};
use crate::transfer_mgr::{DataFailure, DataReject, JobFlags, TokenBucket, PROGRESS_INTERVAL};
use crate::transport::{Connection, ShutdownHandle};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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
pub(super) fn bytes_before(m: &ValidatedManifest, resume: Option<(u32, u64)>) -> u64 {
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
                let res = dialer.open_cancellable(offer, &flags.cancel);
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
        let conn = TransferLink::new(conn, cx.negotiated_caps(peer));
        cx.spawn(
            "xfer-send",
            Box::new(move |tx| {
                let report = Reporter::new(tx.clone(), offer, peer, gen, attempt, base);
                let res = transfer_channel::send_on(
                    conn,
                    &manifest,
                    |i, _| source.open(i),
                    transfer_channel::resume_from_wire(resume),
                    auth,
                    report.paced(bucket, flags),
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
        let base = run.manifest.as_ref().map_or(0, |m| bytes_before(m, pos));
        let auth = authorizer(vec![binding], flags);
        let conn = TransferLink::new(conn, cx.negotiated_caps(peer));
        cx.spawn(
            "xfer-receive",
            Box::new(move |tx| {
                let mut report = Reporter::new(tx.clone(), offer, peer, gen, attempt, base);
                let res = transfer_channel::receive_with_progress(conn, &mut receiver, auth, |n| {
                    report.advance(n)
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
        let meta = &self.meta[&offer];
        let peer = meta.peer;
        let (Some(to), Some(entries)) = (meta.peer2, meta.entries.as_deref()) else {
            return;
        };
        let (Some(b1), Some(b2)) = (cx.binding(peer), cx.binding(to)) else {
            self.ev("relay_no_session");
            return;
        };
        let Ok(manifest) = manifest_of(entries) else {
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
        // The receiver's lease controls relay pacing. Progress belongs to the sender.
        let bucket = self.bucket(to);
        let auth = authorizer(vec![b1, b2], flags.clone());
        let from_conn = TransferLink::new(from_conn, cx.negotiated_caps(peer));
        let to_conn = TransferLink::new(to_conn, cx.negotiated_caps(to));
        cx.spawn(
            "xfer-relay",
            Box::new(move |tx| {
                let report = Reporter::new(tx.clone(), offer, peer, gen, attempt, base);
                let res = transfer_channel::relay_on(
                    from_conn,
                    to_conn,
                    &manifest,
                    transfer_channel::resume_from_wire(resume),
                    auth,
                    report.paced(bucket, flags),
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
    done: u64,
    last: Option<Instant>,
}

impl Reporter {
    fn new(tx: JobTx, offer: OfferId, peer: DeviceId, gen: u64, attempt: u64, base: u64) -> Self {
        Reporter {
            tx,
            offer,
            peer,
            gen,
            attempt,
            done: base,
            last: None,
        }
    }

    /// Both outgoing paths reserve tokens before each chunk. Release the
    /// shared bucket lock before waiting and count only uninterrupted waits.
    fn paced(
        mut self,
        bucket: Arc<Mutex<TokenBucket>>,
        flags: JobFlags,
    ) -> impl FnMut(usize) -> io::Result<()> {
        move |bytes| {
            let wait = bucket.lock().unwrap_or_else(|e| e.into_inner()).reserve(
                Instant::now(),
                bytes as u64,
                flags.is_throttled(),
            );
            pace_sleep(wait, &flags)?;
            self.advance(bytes as u64);
            Ok(())
        }
    }

    fn advance(&mut self, bytes: u64) {
        self.done += bytes;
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
            done: self.done,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paced_progress_includes_resume_offset_and_stops_on_cancel() {
        let (tx, rx) = std::sync::mpsc::channel();
        let flags = JobFlags {
            cancel: Arc::new(AtomicBool::new(false)),
            throttle: Arc::new(AtomicBool::new(true)),
            attempt: 3,
        };
        let report = Reporter::new(
            JobTx::new(tx, Arc::new(|| {})),
            [1; 16],
            [2; 32],
            4,
            flags.attempt,
            91,
        );
        let mut pace = report.paced(Default::default(), flags.clone());
        pace(9).unwrap();
        let progress = rx.try_recv().unwrap().downcast::<Job>().unwrap();
        assert!(matches!(
            *progress,
            Job::Progress {
                gen: 4,
                attempt: 3,
                done: 100,
                ..
            }
        ));
        flags.cancel.store(true, Ordering::Release);
        assert_eq!(pace(5).unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert!(rx.try_recv().is_err());
    }
}
