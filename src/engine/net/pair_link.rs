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
    Send(Vec<PairMsg>),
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
    /// Tutup (`Connection` di-drop) lalu thread berhenti. Tanpa balasan.
    Close,
}

/// Hasil I/O pekerja pairing.
#[derive(Debug)]
pub(crate) enum PairIo {
    Msg(PairMsg),
    /// Baca/tulis/dekode gagal atau tenggat habis (koneksi sudah ditutup pekerja).
    Failed(io::ErrorKind),
    /// Lawan menolak sertifikat kita dengan alert `unknown_ca`: di `pair/1` artinya
    /// jendela pemasangan lawan tertutup. Hanya memengaruhi pesan ke pengguna.
    TargetClosed,
}

/// Pegangan aktor ke satu pekerja pairing.
pub(crate) struct PairLink {
    pub id: PairLinkId,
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
        self.tx.send(PairCmd::Send(msgs)).is_ok()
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
        if let Ok((link, exporter)) = start(conn, &self.link_ids, self.ev.clone()) {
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
                    start(conn, &ids, cx.ev.clone()).map_err(|e| dial_error_io(&e))?;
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
fn start(conn: Connection, ids: &AtomicU64, ev: EvTx) -> io::Result<(PairLink, [u8; 32])> {
    let exporter = conn.exporter(EXPORTER_PAIR, b"")?;
    let id = PairLinkId(ids.fetch_add(1, Ordering::Relaxed) + 1);
    let shutdown = conn.shutdown_handle().ok();
    let (tx, rx) = mpsc::channel();
    let closed = Arc::new(AtomicBool::new(false));
    let flag = closed.clone();
    spawn_named("tetituts-pair-io", move || {
        pair_worker(id, conn, rx, ev, flag)
    })?;
    let link = PairLink {
        id,
        tx,
        closed,
        shutdown,
    };
    Ok((link, exporter))
}

/// Satu frame `pair/1`; lebih dari `MAX_PAIR_MSG_BYTES` ditolak sebelum decode.
/// ponytail: lapisan frame (`transport`, beku) menyangga sampai 64 KiB lebih dulu;
/// penolakan di sini mencegah decode/penyimpanan lebih lanjut, bukan penyanggaan awal (K30-18).
fn read_pair(conn: &mut Connection, timeout: Duration) -> io::Result<PairMsg> {
    conn.set_io_timeout(timeout)?;
    let frame = conn.read_frame()?;
    decode_pair_frame(&frame)
}

fn decode_pair_frame(frame: &[u8]) -> io::Result<PairMsg> {
    if frame.len() > MAX_PAIR_MSG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The pair/1 frame is too large",
        ));
    }
    decode_pair(frame)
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
) {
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
                Ok(Some(frame)) => match decode_pair_frame(&frame) {
                    Ok(msg @ PairMsg::Abort { .. }) => {
                        watching = false;
                        if !report(PairIo::Msg(msg)) {
                            return;
                        }
                    }
                    Ok(msg) => {
                        if held.len() >= PAIR_HELD_MAX {
                            return fail(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "Too many pair/1 frames during the pairing dialog",
                            ));
                        }
                        held.push_back(msg);
                    }
                    Err(e) => return fail(e),
                },
                Err(e) => return fail(e),
            },
            Some(PairCmd::Close) => return,
            Some(PairCmd::Watch) => watching = true,
            Some(PairCmd::Send(msgs)) => {
                for msg in msgs {
                    if let Err(e) = encode_pair(&msg).and_then(|b| conn.write_frame(&b)) {
                        return fail(e);
                    }
                }
            }
            Some(PairCmd::Read(timeout)) => {
                watching = false;
                let result = match held.pop_front() {
                    Some(msg) => Ok(msg),
                    None => read_pair(&mut conn, timeout),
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
