//! I/O pairing per koneksi. Keputusan protokol tetap pada `PairingFlow` di aktor.

use super::*;
use crate::pair_sas::{decode_pair, encode_pair, PairMsg, EXPORTER_PAIR};
use crate::proto::MAX_PAIR_MSG_BYTES;
use crate::transport::ShutdownHandle;
use std::collections::VecDeque;
use std::sync::mpsc::Receiver;

/// Id link pairing (monoton per `Net`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PairLinkId(pub u64);

/// Perintah aktor -> pekerja pairing. Pekerja tidak menyimpan status pairing, hanya
/// mengerjakan I/O blocking yang diperintahkan (lihat [`PairLink`]).
#[derive(Debug)]
enum PairCmd {
    /// Tulis satu frame `pair/1` per pesan, berurutan (`pair_sas::encode_pair` ->
    /// `Connection::write_frame`). Galat tulis -> `PairIo::Failed`.
    Send(Vec<PairMsg>, Option<PairingRequest>),
    /// Baca SATU frame dengan tenggat ini (`Connection::set_io_timeout` lalu
    /// `read_frame`), tolak frame > `MAX_PAIR_MSG_BYTES` sebelum
    /// `decode_pair`. Hasil: `PairIo::Msg` atau `PairIo::Failed`.
    Read(Duration),
    /// Amati koneksi selama dialog SAS terbuka (K30-P10) lewat
    /// `Connection::poll_frame` tanpa membuang byte. `Abort` lawan atau galat/EOF
    /// dilaporkan segera (`Msg`/`Failed`); frame lain DITAHAN di pekerja dan
    /// diserahkan berurutan oleh `Read` berikutnya (keputusan lokal); amatan
    /// berlanjut (EOF/galat tetap dilaporkan) sampai `Read` atau `Abort`.
    /// `Send`/`Close` tetap dilayani selama mengamati.
    Watch,
    /// Selesaikan pengiriman dan tutup koneksi. Tanpa balasan.
    Close,
}

/// Hasil I/O pekerja pairing.
#[derive(Debug)]
pub(crate) enum PairIo {
    Msg(PairMsg),
    /// Display the suggestion while the original Confirm stays queued.
    Review(Option<PairingRequest>),
    /// Baca/tulis/dekode gagal atau tenggat habis (koneksi sudah ditutup pekerja).
    Failed(io::ErrorKind),
    /// Lawan menolak sertifikat kita dengan alert `unknown_ca`: di `pair/1` artinya
    /// jendela pemasangan lawan tertutup. Hanya memengaruhi pesan ke pengguna.
    TargetClosed,
}

/// Pegangan aktor ke satu pekerja pairing.
pub(crate) struct PairLink {
    pub id: PairLinkId,
    pub supports_requests: bool,
    tx: Sender<PairCmd>,
    /// Diset `close()` sebelum pemutusan keras; pekerja tidak melapor setelahnya.
    closed: Arc<AtomicBool>,
    /// Memutus soket dari thread aktor (membangunkan bacaan yang sedang menunggu).
    shutdown: Option<ShutdownHandle>,
}

impl std::fmt::Debug for PairLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairLink")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl PairLink {
    pub fn send(&self, msgs: Vec<PairMsg>) -> bool {
        self.send_with_request(msgs, None)
    }
    pub fn send_with_request(&self, msgs: Vec<PairMsg>, request: Option<PairingRequest>) -> bool {
        self.tx.send(PairCmd::Send(msgs, request)).is_ok()
    }
    pub fn read(&self, timeout: Duration) -> bool {
        self.tx.send(PairCmd::Read(timeout)).is_ok()
    }
    /// Mulai mengamati koneksi sampai `read` berikutnya (dialog SAS terbuka).
    pub fn watch(&self) -> bool {
        self.tx.send(PairCmd::Watch).is_ok()
    }
    /// Tutup SEKARANG: bacaan yang menunggu dibangunkan, kiriman yang belum
    /// terkirim dibuang (K30-20: engine menutup koneksi pairing sendiri).
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.tx.send(PairCmd::Close);
        if let Some(handle) = &self.shutdown {
            let _ = handle.shutdown();
        }
    }
    /// Tutup anggun: pekerja menuntaskan `Send` yang sudah antre lalu menutup.
    pub(super) fn finish(&self) {
        let _ = self.tx.send(PairCmd::Close);
    }
}

/// Event pairing dari pekerja (dibungkus `NetEvent::Pair`).
pub(crate) enum PairNetEvent {
    /// Koneksi `pair/1` MASUK selesai jabat tangan (`Accepted::Pairing`), `E` sudah
    /// dihitung (`Connection::exporter(EXPORTER_PAIR, b"")`), pekerja menunggu perintah.
    Inbound {
        link: PairLink,
        peer_cert: CertificateDer<'static>,
        exporter: [u8; 32],
    },
    /// Koneksi `pair/1` KELUAR (`PairWith`) siap.
    Outbound {
        attempt: u64,
        link: PairLink,
        peer_cert: CertificateDer<'static>,
        exporter: [u8; 32],
        /// Alamat yang berhasil di-dial (bentuk kanonis `RouteTarget`), untuk `PeerRecord.addresses`.
        target: Option<RouteTarget>,
    },
    OutboundFailed {
        attempt: u64,
        error: DialError,
    },
    Io {
        link: PairLinkId,
        io: PairIo,
    },
}

impl ListenCx {
    pub(super) fn accept_pairing(&self, conn: Connection, peer_cert: CertificateDer<'static>) {
        if let Ok((link, exporter)) = start(conn, &self.link_ids, self.ev.clone(), true) {
            self.ev.net(NetEvent::Pair(PairNetEvent::Inbound {
                link,
                peer_cert,
                exporter,
            }));
        }
    }
}

impl Net {
    /// `PairWith`: validasi `endpoint` (`RouteTarget::parse_input(.., DEFAULT_PORT)`;
    /// `Endpoint::Ble` -> `Err(belum_tersedia)` selama `Adapters.ble` kosong), lalu
    /// pekerja: resolve -> TCP -> `transport::connect_pairing` -> `Connection::exporter(
    /// EXPORTER_PAIR, b"")` -> `PairNetEvent::Outbound`/`OutboundFailed`. Tenggat
    /// jabat tangan 2 detik. Tidak membuka jendela terima-masuk.
    pub fn start_pair_outbound(
        &mut self,
        endpoint: &Endpoint,
        attempt: u64,
    ) -> Result<(), EngineError> {
        let target = match endpoint {
            Endpoint::Ip(text) => RouteTarget::parse_input(text, DEFAULT_PORT)
                .map_err(|e| EngineError::new(codes::INVALID_ARGUMENT, e.to_string()))?,
            Endpoint::Ble(id) => {
                // Tanpa `attach_ble`: `belum_tersedia`. Id kandidat harus bentuk `ble://<id>` sah.
                if self.ble.is_none() {
                    return Err(EngineError::not_available());
                }
                format!("ble://{id}")
                    .parse::<RouteTarget>()
                    .map_err(|e| EngineError::new(codes::INVALID_ARGUMENT, e.to_string()))?
            }
        };
        let cx = self.dial_cx();
        let ids = self.link_ids.clone();
        spawn_named("tetituts-pair-dial", move || {
            let result = cx.pair(&target).and_then(|(conn, peer_cert)| {
                let (link, exporter) =
                    start(conn, &ids, cx.ev.clone(), false).map_err(|e| dial_error_io(&e))?;
                Ok(PairNetEvent::Outbound {
                    attempt,
                    link,
                    peer_cert,
                    exporter,
                    target: Some(target),
                })
            });
            cx.ev.net(NetEvent::Pair(result.unwrap_or_else(|error| {
                PairNetEvent::OutboundFailed { attempt, error }
            })));
        })
        .map(|_| ())
        .map_err(|e| EngineError::new(codes::NOT_AVAILABLE, e.to_string()))
    }
}

/// Buka satu pekerja per koneksi pairing. Kedua arah dan semua transport
/// menggunakan exporter dan penomoran yang sama.
fn start(
    conn: Connection,
    ids: &AtomicU64,
    ev: EvTx,
    inbound: bool,
) -> io::Result<(PairLink, [u8; 32])> {
    let exporter = conn.exporter(EXPORTER_PAIR, b"")?;
    let supports_requests = conn.pairing_v2();
    let id = PairLinkId(ids.fetch_add(1, Ordering::Relaxed) + 1);
    let shutdown = conn.shutdown_handle().ok();
    let (tx, rx) = mpsc::channel();
    let closed = Arc::new(AtomicBool::new(false));
    let flag = closed.clone();
    spawn_named("tetituts-pair-io", move || {
        pair_worker(id, conn, rx, ev, flag, inbound)
    })?;
    let link = PairLink {
        id,
        supports_requests,
        tx,
        closed,
        shutdown,
    };
    Ok((link, exporter))
}

// pair/2 permits one extra form of the initiator's Confirm frame. Keep the SAS
// state machine and all pair/1 bytes unchanged. A bare Confirm means manual setup.
fn encode_pair_frame(msg: &PairMsg, request: Option<PairingRequest>) -> io::Result<Vec<u8>> {
    if let (PairMsg::Confirm, Some(request)) = (msg, request) {
        return postcard::to_stdvec(&(msg, request)).map_err(io::Error::other);
    }
    encode_pair(msg)
}

fn read_pair(conn: &mut Connection, timeout: Duration, review: bool) -> io::Result<PairMsg> {
    conn.set_io_timeout(timeout)?;
    let frame = conn.read_frame()?;
    decode_pair_frame(&frame, review).map(|(msg, _)| msg)
}

fn decode_pair_frame(frame: &[u8], review: bool) -> io::Result<(PairMsg, Option<PairingRequest>)> {
    if frame.len() > MAX_PAIR_MSG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The pairing frame is too large",
        ));
    }
    match decode_pair(frame) {
        Ok(msg) => Ok((msg, None)),
        Err(err) if review => {
            let (msg, request): (PairMsg, PairingRequest) =
                proto::decode_limited(frame, MAX_PAIR_MSG_BYTES)?;
            if msg != PairMsg::Confirm || !request.is_consistent() {
                return Err(err);
            }
            Ok((msg, Some(request)))
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
#[test]
fn only_the_initiators_v2_confirm_can_carry_one_request() {
    let request = PairingRequest {
        control: true,
        files: true,
        ..PairingRequest::default()
    };
    let legacy = encode_pair(&PairMsg::Confirm).unwrap();
    let mut frame = encode_pair_frame(&PairMsg::Confirm, Some(request)).unwrap();
    assert_eq!(
        decode_pair_frame(&legacy, true).unwrap(),
        (PairMsg::Confirm, None)
    );
    assert_eq!(
        decode_pair_frame(&frame, true).unwrap(),
        (PairMsg::Confirm, Some(request))
    );
    assert!(decode_pair_frame(&frame, false).is_err());
    assert!(decode_pair_frame(&frame[..frame.len() - 1], true).is_err());
    frame.push(0);
    assert!(decode_pair_frame(&frame, true).is_err());
    let wrong_msg = postcard::to_stdvec(&(PairMsg::ConfirmAck, request)).unwrap();
    assert!(decode_pair_frame(&wrong_msg, true).is_err());
    let both_ways = PairingRequest {
        files_return: true,
        ..request
    };
    let frame = encode_pair_frame(&PairMsg::Confirm, Some(both_ways)).unwrap();
    assert_eq!(
        decode_pair_frame(&frame, true).unwrap(),
        (PairMsg::Confirm, Some(both_ways))
    );
    for conflicting in [
        PairingRequest {
            shared_pointer: true,
            ..request
        },
        // A return direction needs its own feature, not another one.
        PairingRequest {
            clipboard_return: true,
            ..request
        },
        PairingRequest {
            files_return: true,
            ..PairingRequest::default()
        },
    ] {
        let frame = encode_pair_frame(&PairMsg::Confirm, Some(conflicting)).unwrap();
        assert!(decode_pair_frame(&frame, true).is_err());
    }
}

/// Irama pengamat dialog: jeda antarpoll sekaligus kelambatan melayani `Send`/`Close`.
const PAIR_WATCH_SLICE: Duration = Duration::from_millis(50);
/// Batas frame non-Abort yang ditahan selama dialog (protokol sah hanya butuh beberapa).
const PAIR_HELD_MAX: usize = 8;

fn pair_worker(
    id: PairLinkId,
    mut conn: Connection,
    rx: Receiver<PairCmd>,
    ev: EvTx,
    closed: Arc<AtomicBool>,
    inbound: bool,
) {
    let review = inbound && conn.pairing_v2();
    let report = |io: PairIo| ev.net(NetEvent::Pair(PairNetEvent::Io { link: id, io }));
    let fail = |e: io::Error| {
        if !closed.load(Ordering::SeqCst) {
            report(if transport::is_unknown_ca(&e) {
                PairIo::TargetClosed
            } else {
                PairIo::Failed(e.kind())
            });
        }
    };
    let mut first_send = !inbound;
    let mut watching = false;
    // Frame non-Abort yang ditahan sampai `Read` (keputusan lokal). Pengamatan
    // berlanjut agar EOF/galat tetap tertangkap; antrean dibatasi.
    let mut held: VecDeque<PairMsg> = VecDeque::new();
    loop {
        let cmd = if watching {
            match rx.try_recv() {
                Ok(cmd) => Some(cmd),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => return,
            }
        };
        if closed.load(Ordering::SeqCst) {
            return;
        }
        match cmd {
            None => match conn.poll_frame(PAIR_WATCH_SLICE) {
                Ok(None) => {}
                Ok(Some(frame)) => match decode_pair_frame(&frame, review) {
                    Ok((msg @ PairMsg::Abort { .. }, _)) => {
                        watching = false;
                        if !report(PairIo::Msg(msg)) {
                            return;
                        }
                    }
                    Ok((msg, request)) => {
                        if held.len() >= PAIR_HELD_MAX {
                            return fail(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "Too many pair/1 frames during the pairing dialog",
                            ));
                        }
                        // Never replace a request the receiver is already reviewing.
                        if review
                            && held.is_empty()
                            && msg == PairMsg::Confirm
                            && !report(PairIo::Review(request))
                        {
                            return;
                        }
                        #[cfg(any(test, feature = "testkit"))]
                        if held.is_empty() && msg == PairMsg::Confirm {
                            ev.buffered_pair_confirms.fetch_add(1, Ordering::SeqCst);
                        }
                        held.push_back(msg);
                    }
                    Err(e) => return fail(e),
                },
                Err(e) => return fail(e),
            },
            Some(PairCmd::Close) => return conn.finish_pairing(),
            Some(PairCmd::Watch) => watching = true,
            Some(PairCmd::Send(msgs, request)) => {
                if first_send {
                    first_send = false;
                    if let Err(e) = conn.check_pairing_rejection() {
                        return fail(e);
                    }
                }
                for msg in msgs {
                    if let Err(e) =
                        encode_pair_frame(&msg, request).and_then(|b| conn.write_frame(&b))
                    {
                        return fail(e);
                    }
                }
            }
            Some(PairCmd::Read(timeout)) => {
                watching = false;
                let result = match held.pop_front() {
                    Some(msg) => Ok(msg),
                    None => read_pair(&mut conn, timeout, review),
                };
                match result {
                    Ok(msg) => {
                        if !report(PairIo::Msg(msg)) {
                            return;
                        }
                    }
                    Err(e) => return fail(e),
                }
            }
        }
    }
}
