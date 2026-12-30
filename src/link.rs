//! Tautan non-blocking dan mux (fitur `net`).
//!
//! Aturan `Mux` (mengikat WS-12): satu `mio::Poll` dan **satu** `mio::Waker`
//! per mux. Antrean keluar `MuxHandle` dan `DuplexIo` non-soket
//! membangunkan loop lewat `Waker` yang sama. Mux adalah satu-satunya pemegang
//! kuat token umur sesi; `ControlBinding` dan koneksi data hanya memegang `Weak`.
//!
//! # Kawat
//! `[u32 panjang BE][tag][isi]`, panjang (tag + isi) 1..=64 KiB. Tag 1-5 = frame
//! lease, 6 = `Msg` (satu `Message` <= 16 KiB), 7 = `Part` (potongan menurut
//! [`MuxConfig::part_bytes`]). Pesan normal yang `allowed_in_part` dikirim lewat
//! `Part` bila terenkode > 16 KiB ATAU > `part_bytes` (rute lambat: > 2 KiB, walau
//! muat inline), supaya tak ada frame normal lebih besar dari satu potongan di
//! depan frame tinggi. Frame, tag, atau `Part` yang melanggar aturan menutup
//! koneksi (`Closed(InvalidData)`).
//!
//! Satu-satunya pengecualian anggaran "satu `Part`" di rute lambat: pesan normal
//! yang `!allowed_in_part` (hanya `Hello` dan `MonitorsChanged` yang dapat melebihi
//! `part_bytes`: <= 32 monitor, id <= 64 B, kira-kira 3 KiB) dikirim inline.
//! Batas atasnya `MAX_INLINE_MSG_BYTES` (16 KiB; lebih besar = dibuang dan dihitung di
//! `rejected_msgs`). Keduanya hanya dikirim sekali per sesi/perubahan monitor, bukan
//! saat pesan besar mengalir, jadi tidak ditolak.
//!
//! # Prioritas dan anggaran in-flight
//! Dua antrean keluar. TINGGI: frame lease, input, dan `Message` berprioritas
//! tinggi. NORMAL: pesan lain dan `Part`. Urutan pilih tiap kali buffer keluar
//! TLS kosong: (1) keluaran internal (Pong/Ping keepalive), (2) antrean tinggi
//! (digabung per batch kecil), (3) potongan `Part` aktif berikutnya, (4) pesan
//! normal berikutnya. Pada BLE, pesan transfer di depan antrean boleh menyela teks
//! clipboard yang sedang dipotong agar tawaran tidak kedaluwarsa saat mengantre.
//! Isi plaintext ke `rustls` HANYA bila `!wants_write()`,
//! artinya penulisan sebelumnya sudah tuntas ke lapisan bawah (soket atau
//! `DuplexIo`). Jadi di depan sebuah frame tinggi paling banyak ada: satu frame
//! (satu `Part` + kepala, paling banyak dua record TLS) yang sudah di buffer TLS,
//! ditambah byte yang sudah diterima lapisan bawah. Lapisan bawah dibatasi: soket
//! TCP kendali meminta `SO_SNDBUF` sesuai `MuxConfig::send_buffer_bytes`
//! (maksimum 64 KiB, rute lambat 8 KiB);
//! untuk `NbIo::Generic` anggarannya adalah satu frame yang belum diserahkan ke
//! bawah (kapasitas penyangga `DuplexIo` adalah anggaran lapisan itu sendiri).
//! Penulisan SELALU diteruskan sampai `WouldBlock` atau habis; minat WRITABLE
//! soket didaftarkan ulang hanya selama penulisan tertahan.
//!
//! `SO_SNDBUF` (hanya `NbIo::Tcp`): Linux menggandakan nilai `setsockopt` dan
//! `getsockopt` mengembalikan nilai ganda, jadi di Linux mux meminta
//! `send_buffer_bytes / 2`. Bila hasil pembacaan balik > 64 KiB, mux meminta
//! separuhnya sekali lagi. Kernel yang menetapkan minimum lebih besar tetap
//! dapat dipakai. Rute lambat (`MuxConfig::for_route(Slow)`) memakai 8 KiB (~0.4 s
//! pada 20 KiB/s): penyangga 64 KiB = ~3.2 s di depan frame tinggi, dan lease lambat
//! (K-WS12-6) hanya bertahan bila RTT < 750 ms. Harga: throughput TCP lambat
//! ~ 8 KiB / RTT (angka akhir ditetapkan GF-PERF).
//!
//! # Penggabungan di antrean tinggi (hanya yang belum diserahkan ke TLS)
//! `send_input` menggabung dengan ekor antrean tinggi bila lease sama: `MoveTo`
//! digantikan `MoveTo` yang lebih baru; `Motion` dijumlahkan (saturasi `i32`).
//! Tidak pernah melintasi `Down`/`Up`/`Scroll` atau frame lain (hanya ekor yang
//! bersebelahan). `seq` frame `Input` diberikan mux saat frame diserialisasi
//! (penghitung tunggal monoton naik mulai 1, setelah penggabungan; `lease::Receiver`
//! hanya menuntut naik). Frame `Input` lewat `send_frame` dikirim apa adanya.
//!
//! # Batas kirim dan semantik galat
//! Tidak ada panggilan kirim yang memblokir. Antrean tinggi penuh (dan tidak
//! dapat digabung) -> `Overflow`; antrean normal penuh (jumlah atau byte) ->
//! `Backpressure`; mux tertutup atau sedang ditutup -> `Closed`. Pesan yang tak
//! dapat dienkode (melanggar batas bidang, > 16 KiB tetapi tidak boleh lewat
//! `Part`, atau > `MAX_MSG_BYTES`) adalah bug pemanggil: DIBUANG dan dihitung di
//! [`MuxHandle::rejected_msgs`] (`SendError` beku, tidak punya varian untuk ini).
//!
//! # Keepalive
//! Mux mengirim `Ping` tiap `keepalive_interval` (2 s) dengan `n` pada rentang
//! RESERVASI `n >= KEEPALIVE_N_BASE` (`0xFFFF_0000`). `Ping` rentang itu dijawab
//! `Pong` otomatis dan TIDAK diteruskan ke `Inbound`; `Pong` rentang itu ditelan.
//! `Ping` dan `Pong` lain (n < `KEEPALIVE_N_BASE`) diteruskan apa adanya ke
//! `Inbound::Msg` dan TIDAK dijawab otomatis: engine yang memutuskan. Mati bila
//! tak ada satu byte pun masuk selama `dead_after` (6 s) -> `Closed(TimedOut)`.
//! Selama saluran masuk penuh (konsumen lambat) pemeriksaan mati ditunda.
//!
//! # Konvensi `Inbound::Closed(kind)` (dikirim tepat sekali, terakhir)
//! * `ConnectionAborted`: lawan menutup bersih (`close_notify`).
//! * `UnexpectedEof`: lawan menutup soket tanpa `close_notify`.
//! * `TimedOut`: keepalive mati.
//! * `InvalidData`: protocol violation or a TLS error, including alerts from the other device.
//! * `NotConnected`: kita sendiri menutup (`close()` atau handle terakhir
//!   dijatuhkan), apa pun cara lawan merespons.
//! * jenis galat I/O soket lain (`ConnectionReset`, `BrokenPipe`, ...) apa adanya.
//!
//! Urutan akhir: antrean dibuang, alert/`close_notify` yang antre dikirim
//! (best effort), token umur DIJATUHKAN, I/O ditutup, baru `Closed` dikirim,
//! lalu `Receiver` terputus. Jadi saat `Closed` terbaca `is_alive()` sudah false.
//!
//! # `close()` dan `Drop`
//! `close()` (dan jatuhnya handle terakhir) menolak kiriman baru (`Closed`),
//! MENGURAS antrean yang ada dengan tenggat `close_grace` (2 s), mengirim
//! `close_notify`, menutup sisi tulis TCP, lalu menunggu lawan menutup (atau
//! tenggat) agar tidak terjadi RST yang membuang `close_notify`. Sisa antrean
//! saat tenggat habis dibuang.
//!
//! # Saluran masuk berbatas
//! `Receiver<Inbound>` adalah `sync_channel(inbound_capacity)`. Saat penuh mux
//! berhenti membaca (backpressure ke lawan), menyimpan SATU item yang belum
//! terkirim, dan tidak membuang frame. Konsumen yang menguras `Receiver` tidak
//! membangunkan mux, jadi HANYA selama saluran penuh `poll` memakai batas waktu
//! pendek `inbound_retry` (5 ms); di luar itu tidur sampai Waker atau tenggat
//! terdekat (keepalive/mati), tanpa polling. `Receiver` yang dijatuhkan membuat
//! kiriman masuk dibuang (mux tetap hidup sampai ditutup).
//!
//! Batasan yang diketahui: konsumen WAJIB menguras `Receiver` atau menjatuhkannya.
//! Selama `stalled` dan konsumen tak pernah menguras, mux polling tiap 5 ms dan token
//! umur tetap hidup walau lawan sudah EOF (`check_end` menunda). Saat berakhir,
//! `Closed` dikirim dengan `try_send` berulang sampai `close_grace`; bila konsumen tak
//! pernah menguras, `Closed` tidak terkirim (thread mux tetap berhenti, `Receiver`
//! terputus). `MuxHandle::reject` mengembalikan `Ok` untuk pesan yang dibuang
//! (`SendError` beku tidak punya varian untuk itu; lihat `rejected_msgs`).
//!
//! # Tes
//! `loop_iterations()` menghitung putaran loop; idle tanpa lalu lintas tidak
//! berputar (timeout poll dihitung dari tenggat terdekat).

use crate::control_session::{Frame, SessionId};
use crate::lease::Input;
use crate::ports::DuplexIo;
use crate::proto::{
    decode_msg_frame, encode_msg_frame, DeviceId, FrameTag, Message, PartReader, PartWriter,
    Priority, RouteClass, MAX_FRAME_BYTES, MAX_INLINE_MSG_BYTES, MAX_PART_BYTES,
    MAX_PART_BYTES_SLOW,
};
use mio::{Events, Interest, Poll, Token, Waker};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// Label exporter TLS koneksi kendali untuk rahasia pengikatan (32 byte).
pub const EXPORTER_CONTROL_BIND: &[u8] = b"EXPORTER-Tetituts-Control-Bind-v2";
/// Awalan masukan HMAC bukti pengikatan kanal data.
pub const DATA_BIND_CONTEXT: &[u8] = b"tetituts-data-bind-v2";

/// Rahasia 32 byte dari exporter kendali + `Weak` ke token umur sesi + `DeviceId`
/// peer + generasi sesi. Klon tidak memperpanjang umur sesi.
#[derive(Clone)]
pub struct ControlBinding {
    secret: [u8; 32],
    lifetime: Weak<()>,
    peer: DeviceId,
    generation: u64,
}

impl ControlBinding {
    pub fn new(secret: [u8; 32], lifetime: Weak<()>, peer: DeviceId, generation: u64) -> Self {
        Self {
            secret,
            lifetime,
            peer,
            generation,
        }
    }
    pub fn peer(&self) -> DeviceId {
        self.peer
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// `false` setelah mux berhenti (token umur dijatuhkan).
    pub fn is_alive(&self) -> bool {
        self.lifetime.strong_count() > 0
    }
    /// Klon `Weak` token umur (tidak memperpanjang umur sesi).
    pub(crate) fn lifetime(&self) -> Weak<()> {
        self.lifetime.clone()
    }
    /// Rahasia hanya untuk menghitung bukti; tidak pernah dikirim.
    pub fn secret(&self) -> &[u8; 32] {
        &self.secret
    }
}

impl std::fmt::Debug for ControlBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlBinding")
            .field("peer", &self.peer)
            .field("generation", &self.generation)
            .field("alive", &self.is_alive())
            .finish_non_exhaustive()
    }
}

pub enum NbIo {
    Tcp(mio::net::TcpStream),
    Generic(Box<dyn DuplexIo>),
}

pub struct NbConnection {
    pub tls: rustls::Connection,
    pub io: NbIo,
    pub peer: DeviceId,
    /// Token umur; hanya mux yang memegangnya.
    pub lifetime: Arc<()>,
    pub binding: ControlBinding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// Antrean tinggi penuh.
    Overflow,
    /// Antrean normal penuh.
    Backpressure,
    Closed,
}

#[derive(Debug)]
pub enum Inbound {
    Frame(Frame),
    Msg(Message),
    Closed(io::ErrorKind),
}

// ------------------------------------------------------------------ konfigurasi

/// Batas atas `SO_SNDBUF` soket kendali.
pub const MAX_SEND_BUFFER_BYTES: usize = 64 * 1024;
/// `SO_SNDBUF` kelas rute lambat (~0.4 s pada 20 KiB/s; K-WS12-6).
const SLOW_SEND_BUFFER_BYTES: usize = 8 * 1024;
/// `Ping`/`Pong` dengan `n >= KEEPALIVE_N_BASE` milik keepalive mux (lihat kepala berkas).
pub const KEEPALIVE_N_BASE: u32 = 0xFFFF_0000;

/// Konfigurasi mux. Nilai 0 (atau `Duration::ZERO`) pada bidang apa pun berarti
/// "bawaan rute cepat" (tidak pernah membuat mux macet). Nilai di luar batas
/// ditolak `Mux::spawn` dengan `InvalidInput`: `part_bytes` > `MAX_PART_BYTES`,
/// `send_buffer_bytes` > [`MAX_SEND_BUFFER_BYTES`], `dead_after <= keepalive_interval`.
#[derive(Clone, Debug)]
pub struct MuxConfig {
    /// Kapasitas antrean tinggi (jumlah frame). Bawaan 256.
    pub high_queue: usize,
    /// Kapasitas antrean normal (jumlah pesan). Bawaan 1024.
    pub normal_queue: usize,
    /// Ukuran potongan `Part` (byte). Bawaan 16 KiB (rute cepat) / 2 KiB (lambat).
    pub part_bytes: usize,
    /// Batas total byte pesan normal yang menunggu (pesan pertama selalu
    /// diterima walau lebih besar). Bawaan 8 MiB.
    pub normal_queue_bytes: usize,
    /// Kapasitas saluran masuk (jumlah item). Bawaan 64.
    pub inbound_capacity: usize,
    /// Jarak `Ping` keepalive. Bawaan 2 detik.
    pub keepalive_interval: Duration,
    /// Mati bila tak ada byte masuk selama ini. Bawaan 6 detik.
    pub dead_after: Duration,
    /// Tenggat pengurasan dan penantian saat `close()`. Bawaan 2 detik.
    pub close_grace: Duration,
    /// `SO_SNDBUF` soket TCP kendali (nilai yang dikehendaki; di Linux mux meminta
    /// setengahnya karena kernel menggandakan). Bawaan dan maksimum 64 KiB; kelas
    /// lambat 8 KiB.
    pub send_buffer_bytes: usize,
    /// Batas waktu poll HANYA selama saluran masuk penuh. Bawaan 5 ms.
    pub inbound_retry: Duration,
}

impl MuxConfig {
    /// Bawaan menurut kelas rute: ukuran potongan 16 KiB (cepat) atau 2 KiB (lambat);
    /// `send_buffer_bytes` 64 KiB (cepat) atau 8 KiB (lambat, ~0.4 s pada 20 KiB/s; alasan
    /// dan harganya di kepala berkas).
    pub fn for_route(class: RouteClass) -> Self {
        Self {
            high_queue: 256,
            normal_queue: 1024,
            part_bytes: match class {
                RouteClass::Fast => MAX_PART_BYTES,
                RouteClass::Slow => MAX_PART_BYTES_SLOW,
            },
            normal_queue_bytes: 8 * 1024 * 1024,
            inbound_capacity: 64,
            keepalive_interval: Duration::from_secs(2),
            dead_after: Duration::from_secs(6),
            close_grace: Duration::from_secs(2),
            send_buffer_bytes: match class {
                RouteClass::Fast => MAX_SEND_BUFFER_BYTES,
                RouteClass::Slow => SLOW_SEND_BUFFER_BYTES,
            },
            inbound_retry: Duration::from_millis(5),
        }
    }

    /// Ganti nol dengan bawaan dan periksa batas.
    fn resolved(&self) -> io::Result<MuxConfig> {
        let d = MuxConfig::for_route(RouteClass::Fast);
        fn pick<T: PartialEq + Default + Copy>(v: T, dflt: T) -> T {
            if v == T::default() {
                dflt
            } else {
                v
            }
        }
        let c = MuxConfig {
            high_queue: pick(self.high_queue, d.high_queue),
            normal_queue: pick(self.normal_queue, d.normal_queue),
            part_bytes: pick(self.part_bytes, d.part_bytes),
            normal_queue_bytes: pick(self.normal_queue_bytes, d.normal_queue_bytes),
            inbound_capacity: pick(self.inbound_capacity, d.inbound_capacity),
            keepalive_interval: pick(self.keepalive_interval, d.keepalive_interval),
            dead_after: pick(self.dead_after, d.dead_after),
            close_grace: pick(self.close_grace, d.close_grace),
            send_buffer_bytes: pick(self.send_buffer_bytes, d.send_buffer_bytes),
            inbound_retry: pick(self.inbound_retry, d.inbound_retry),
        };
        let bad = |why: &str| Err(io::Error::new(io::ErrorKind::InvalidInput, why.to_owned()));
        if c.part_bytes > MAX_PART_BYTES {
            return bad("part_bytes melebihi MAX_PART_BYTES");
        }
        if c.send_buffer_bytes > MAX_SEND_BUFFER_BYTES {
            return bad("send_buffer_bytes melebihi 64 KiB");
        }
        if c.dead_after <= c.keepalive_interval {
            return bad("dead_after must be greater than keepalive_interval");
        }
        Ok(c)
    }
}

impl Default for MuxConfig {
    /// Nilai pakai rute cepat.
    fn default() -> Self {
        Self::for_route(RouteClass::Fast)
    }
}

// ------------------------------------------------------------------ keadaan bersama

const WAKE: Token = Token(0);
const TCP: Token = Token(1);
/// Frame tinggi berurutan digabung ke satu penulisan TLS sampai sebesar ini.
const BATCH_BYTES: usize = 2048;
/// A stream of very small reads must give outbound input a turn too.
const READS_PER_TURN: usize = 8;
/// Batas keluaran internal (Pong/Ping) yang belum tertulis.
const MAX_INTERNAL: usize = 8;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(feature = "dev-hooks")]
pub(crate) struct InputTrace {
    pub log: Arc<crate::engine::control::LatencyLog>,
    pub first: u64,
    pub last: u64,
    pub count: u64,
}

enum High {
    /// Frame sudah berkawat (`[len][tag][isi]`).
    Wire(Vec<u8>),
    /// Input yang `seq`-nya diberikan saat diserialisasi.
    Input {
        lease: SessionId,
        input: Input,
        coalesce: bool,
        #[cfg(feature = "dev-hooks")]
        trace: Option<InputTrace>,
    },
}

enum Normal {
    Inline(Vec<u8>),
    Parts(PartWriter),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NormalKind {
    Text,
    Transfer,
    Other,
}

impl NormalKind {
    fn of(m: &Message) -> Self {
        match m {
            Message::ClipData { .. }
            | Message::ClipOffer {
                payload: crate::proto::ClipPayload::Text(_),
                ..
            } => Self::Text,
            Message::TransferOffer { .. }
            | Message::TransferAnswer { .. }
            | Message::TransferPreparing { .. }
            | Message::TransferCancel { .. }
            | Message::TransferVerified { .. }
            | Message::TransferDone { .. } => Self::Transfer,
            _ => Self::Other,
        }
    }
}

impl Normal {
    fn size(&self) -> usize {
        match self {
            Normal::Inline(w) => w.len(),
            Normal::Parts(w) => w.total_len(),
        }
    }
}

#[derive(Default)]
struct Queues {
    high: VecDeque<High>,
    normal: VecDeque<(NormalKind, Normal)>,
    normal_bytes: usize,
    closing: bool,
    closed: bool,
}

struct Shared {
    q: Mutex<Queues>,
    waker: Arc<Waker>,
    iterations: AtomicU64,
    #[cfg(test)]
    write_probe: std::sync::OnceLock<Mutex<tests::WriteProbe>>,
    // Sequence in the upper word, round trip in microseconds below (zero
    // for a missed reply). Polls of the same sample must not count twice.
    rtt_sample: AtomicU64,
    // Input crossed this link in either direction since the last look.
    input_seen: AtomicBool,
    // Only the last incomplete ClipData version and arrival time, never its text.
    clip_part: Mutex<Option<(u64, Instant)>>,
    rejected: AtomicU64,
    next_stream: AtomicU32,
    cfg: MuxConfig,
}

impl Shared {
    fn wake(&self) {
        let _ = self.waker.wake();
    }

    fn push_high_wire(&self, wire: Vec<u8>) -> Result<(), SendError> {
        let mut q = lock(&self.q);
        if q.closing || q.closed {
            return Err(SendError::Closed);
        }
        if q.high.len() >= self.cfg.high_queue {
            return Err(SendError::Overflow);
        }
        #[cfg(test)]
        if let Some(probe) = self.write_probe.get() {
            lock(probe).enqueue();
        }
        q.high.push_back(High::Wire(wire));
        drop(q);
        self.wake();
        Ok(())
    }

    fn push_input(
        &self,
        lease: SessionId,
        input: Input,
        coalesce: bool,
        #[cfg(feature = "dev-hooks")] trace: Option<InputTrace>,
    ) -> Result<(), SendError> {
        let mut q = lock(&self.q);
        if q.closing || q.closed {
            return Err(SendError::Closed);
        }
        self.input_seen.store(true, Ordering::Relaxed);
        if let Some(High::Input {
            lease: tail_lease,
            input: tail,
            coalesce: true,
            #[cfg(feature = "dev-hooks")]
                trace: tail_trace,
        }) = q.high.back_mut()
        {
            if coalesce && *tail_lease == lease {
                let merged = match (&mut *tail, input) {
                    (Input::MoveTo { .. }, Input::MoveTo { .. }) => {
                        *tail = input;
                        true
                    }
                    (Input::Motion { dx, dy }, Input::Motion { dx: ax, dy: ay }) => {
                        *dx = dx.saturating_add(ax);
                        *dy = dy.saturating_add(ay);
                        true
                    }
                    _ => false,
                };
                if merged {
                    #[cfg(feature = "dev-hooks")]
                    if let Some(tail) = tail_trace {
                        if let Some(next) = trace {
                            tail.last = next.last;
                            tail.count += next.count;
                        } else {
                            tail.last = 0; // incomplete attribution
                        }
                    }
                    return Ok(());
                }
            }
        }
        if q.high.len() >= self.cfg.high_queue {
            return Err(SendError::Overflow);
        }
        q.high.push_back(High::Input {
            lease,
            input,
            coalesce,
            #[cfg(feature = "dev-hooks")]
            trace,
        });
        drop(q);
        self.wake();
        Ok(())
    }

    fn push_normal(&self, kind: NormalKind, item: Normal) -> Result<(), SendError> {
        let size = item.size();
        let mut q = lock(&self.q);
        if q.closing || q.closed {
            return Err(SendError::Closed);
        }
        let full = q.normal.len() >= self.cfg.normal_queue
            || (!q.normal.is_empty() && q.normal_bytes + size > self.cfg.normal_queue_bytes);
        if full {
            return Err(SendError::Backpressure);
        }
        q.normal_bytes += size;
        q.normal.push_back((kind, item));
        drop(q);
        self.wake();
        Ok(())
    }

    fn request_close(&self) {
        lock(&self.q).closing = true;
        self.wake();
    }
}

fn wire_tagged(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(5 + body.len());
    v.extend_from_slice(&((1 + body.len()) as u32).to_be_bytes());
    v.push(tag);
    v.extend_from_slice(body);
    v
}

/// Bungkus muatan yang sudah memuat tag di byte pertama (`Frame::encode`).
fn wire_payload(payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(4 + payload.len());
    v.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    v.extend_from_slice(payload);
    v
}

// ------------------------------------------------------------------ API publik

/// Minta `SO_SNDBUF` menurut kelas rute. Jika nilai aktual melebihi 64 KiB,
/// coba separuhnya sekali. Sebagian kernel tetap menjepit nilai lebih tinggi.
fn set_send_buffer(s: &mio::net::TcpStream, want: usize) -> io::Result<()> {
    let sock = socket2::SockRef::from(s);
    let mut ask = if cfg!(target_os = "linux") {
        want / 2
    } else {
        want
    };
    for attempt in 0..2 {
        sock.set_send_buffer_size(ask)?;
        if sock.send_buffer_size()? <= MAX_SEND_BUFFER_BYTES {
            return Ok(());
        }
        if attempt == 0 {
            ask /= 2;
        }
    }
    Ok(())
}

pub struct Mux;

impl Mux {
    /// Mulai thread I/O untuk `conn`. Lihat kepala berkas untuk semantik.
    pub fn spawn(conn: NbConnection, cfg: MuxConfig) -> io::Result<(MuxHandle, Receiver<Inbound>)> {
        Self::spawn_for_link(conn, cfg, false)
    }

    pub(crate) fn spawn_for_link(
        conn: NbConnection,
        cfg: MuxConfig,
        is_ble: bool,
    ) -> io::Result<(MuxHandle, Receiver<Inbound>)> {
        let cfg = cfg.resolved()?;
        let NbConnection {
            tls,
            io,
            peer: _,
            lifetime,
            binding,
        } = conn;
        let poll = Poll::new()?;
        let waker = Arc::new(Waker::new(poll.registry(), WAKE)?);
        let io = match io {
            NbIo::Tcp(mut s) => {
                s.set_nodelay(true)?;
                set_send_buffer(&s, cfg.send_buffer_bytes)?;
                poll.registry().register(&mut s, TCP, Interest::READABLE)?;
                Io::Tcp(s)
            }
            NbIo::Generic(mut g) => {
                // Klosur hanya `wake()` (dapat dipanggil dari thread mana pun).
                let w = waker.clone();
                g.set_waker(Arc::new(move || {
                    let _ = w.wake();
                }));
                Io::Generic(g)
            }
        };
        let shared = Arc::new(Shared {
            q: Mutex::new(Queues::default()),
            waker,
            iterations: AtomicU64::new(0),
            #[cfg(test)]
            write_probe: std::sync::OnceLock::new(),
            rtt_sample: AtomicU64::new(0),
            input_seen: AtomicBool::new(false),
            clip_part: Mutex::new(None),
            rejected: AtomicU64::new(0),
            next_stream: AtomicU32::new(0),
            cfg: cfg.clone(),
        });
        let (in_tx, in_rx) = mpsc::sync_channel(cfg.inbound_capacity);
        let now = Instant::now();
        let engine = Engine {
            tls,
            io,
            shared: shared.clone(),
            lifetime: Some(lifetime),
            internal: VecDeque::new(),
            active: None,
            is_ble,
            clipboard: None,
            clipboard_turn: false,
            scratch: Vec::new(),
            next_seq: 0,
            inbuf: Vec::new(),
            inpos: 0,
            parts: PartReader::new(),
            in_tx,
            stalled: None,
            last_rx: now,
            next_ping: now + cfg.keepalive_interval,
            pending_ping: None,
            ping_count: 0,
            closing: None,
            notified: false,
            shut_write: false,
            clean_close: false,
            peer_eof: false,
            write_interest: false,
            closed_sent: false,
        };
        crate::priority::spawn("tetituts-mux", move || run(engine, poll))?;
        Ok((
            MuxHandle {
                inner: Arc::new(HandleInner { shared, binding }),
            },
            in_rx,
        ))
    }
}

struct HandleInner {
    shared: Arc<Shared>,
    binding: ControlBinding,
}

impl Drop for HandleInner {
    /// Handle terakhir dijatuhkan = `close()`.
    fn drop(&mut self) {
        self.shared.request_close();
    }
}

/// Pegangan kirim ke mux. Tidak pernah memblokir.
#[derive(Clone)]
pub struct MuxHandle {
    inner: Arc<HandleInner>,
}

impl MuxHandle {
    /// Upper bound of a ten-millisecond bucket. Zero means no recent reply.
    pub(crate) fn rtt_ms(&self) -> Option<u32> {
        let micros = self.rtt_sample().1;
        (micros != 0).then_some(micros.div_ceil(10_000) * 10)
    }

    pub(crate) fn rtt_sample(&self) -> (u32, u32) {
        let sample = self.shared().rtt_sample.load(Ordering::Relaxed);
        ((sample >> 32) as u32, sample as u32)
    }

    /// Whether input crossed this link in either direction since the last call.
    pub(crate) fn take_input_seen(&self) -> bool {
        self.shared().input_seen.swap(false, Ordering::Relaxed)
    }

    /// A standby can be older than the last active session. Allocate a new
    /// generation before handing out the first clone of its control binding.
    pub(crate) fn activate_standby(&mut self) {
        let inner = Arc::get_mut(&mut self.inner).expect("exclusive standby handle");
        inner.binding.generation = crate::transport::next_generation();
    }

    fn shared(&self) -> &Shared {
        &self.inner.shared
    }

    pub fn send_frame(&self, f: Frame) -> Result<(), SendError> {
        self.shared().push_high_wire(wire_payload(&f.encode()))
    }

    /// Mux memberi `seq` (monoton naik, setelah penggabungan) lalu mengirim `Frame::Input`.
    pub fn send_input(&self, lease: SessionId, input: Input) -> Result<(), SendError> {
        self.shared().push_input(
            lease,
            input,
            true,
            #[cfg(feature = "dev-hooks")]
            None,
        )
    }

    /// Pertahankan posisi masuk ke layar tujuan saat gerakan berikutnya masih mengantre.
    pub(crate) fn send_entry_input(&self, lease: SessionId, input: Input) -> Result<(), SendError> {
        self.shared().push_input(
            lease,
            input,
            false,
            #[cfg(feature = "dev-hooks")]
            None,
        )
    }

    #[cfg(feature = "dev-hooks")]
    pub(crate) fn send_traced_input(
        &self,
        lease: SessionId,
        input: Input,
        entry: bool,
        trace: InputTrace,
    ) -> Result<(), SendError> {
        self.shared().push_input(lease, input, !entry, Some(trace))
    }

    /// Kelas dari `Message::priority()`.
    pub fn send_msg(&self, m: Message) -> Result<(), SendError> {
        let sh = self.shared();
        if m.validate().is_err() {
            return self.reject();
        }
        let data = crate::proto::encode(&m);
        let priority = m.priority();
        // Pada rute lambat, pesan yang masih muat inline dapat perlu dipotong.
        let part_limit = sh.cfg.part_bytes.min(MAX_INLINE_MSG_BYTES);
        if priority == Priority::Normal && data.len() > part_limit && m.allowed_in_part() {
            let stream = sh.next_stream.fetch_add(1, Ordering::Relaxed);
            return match PartWriter::from_validated(stream, data, sh.cfg.part_bytes) {
                Ok(writer) => sh.push_normal(NormalKind::of(&m), Normal::Parts(writer)),
                Err(_) => self.reject(),
            };
        }
        if data.len() > MAX_INLINE_MSG_BYTES {
            return self.reject();
        }
        let wire = wire_tagged(FrameTag::Msg.as_u8(), &data);
        match priority {
            Priority::High => sh.push_high_wire(wire),
            Priority::Normal => sh.push_normal(NormalKind::of(&m), Normal::Inline(wire)),
        }
    }

    fn reject(&self) -> Result<(), SendError> {
        let sh = self.shared();
        sh.rejected.fetch_add(1, Ordering::Relaxed);
        if lock(&sh.q).closed {
            Err(SendError::Closed)
        } else {
            Ok(())
        }
    }

    pub fn binding(&self) -> ControlBinding {
        self.inner.binding.clone()
    }

    /// Menolak kiriman baru, mengurasi antrean dengan tenggat `close_grace`,
    /// mengirim `close_notify`, lalu berhenti (lihat kepala berkas).
    pub fn close(&self) {
        self.shared().request_close();
    }

    pub(crate) fn last_clip_part(&self, version: u64) -> Option<Instant> {
        lock(&self.shared().clip_part)
            .filter(|(v, _)| *v == version)
            .map(|(_, at)| at)
    }

    /// Jumlah putaran loop mux (untuk tes idle: tidak boleh berputar saat diam).
    pub fn loop_iterations(&self) -> u64 {
        self.shared().iterations.load(Ordering::Relaxed)
    }

    /// Jumlah pesan yang dibuang `send_msg` karena tak dapat dienkode (bug pemanggil).
    pub fn rejected_msgs(&self) -> u64 {
        self.shared().rejected.load(Ordering::Relaxed)
    }
}

// K-2 serializes ClipData as discriminant 13, version, UTF-8 byte count,
// then the text. Decode only this fixed-size prefix, without allocating or
// requiring fragments to end on a character boundary. Other messages and
// inconsistent length fields cannot keep a clipboard request alive.
fn partial_clip_version(prefix: &[u8], total: usize) -> Option<u64> {
    let ((tag, version, size), rest) =
        postcard::take_from_bytes::<(u32, u64, usize)>(prefix).ok()?;
    (tag == 13
        && size <= crate::proto::MAX_CLIP_TEXT_BYTES
        && total.checked_sub(prefix.len() - rest.len()) == Some(size))
    .then_some(version)
}

// ------------------------------------------------------------------ loop

enum Io {
    Tcp(mio::net::TcpStream),
    Generic(Box<dyn DuplexIo>),
}

impl Read for Io {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Io::Tcp(s) => s.read(buf),
            Io::Generic(g) => g.try_read(buf),
        }
    }
}

impl Write for Io {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Io::Tcp(s) => s.write(buf),
            Io::Generic(g) => g.try_write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_owned())
}

struct Engine {
    tls: rustls::Connection,
    io: Io,
    shared: Arc<Shared>,
    /// Satu-satunya referensi kuat token umur sesi.
    lifetime: Option<Arc<()>>,
    /// Pong/Ping keepalive (tidak terkena batas antrean, dibatasi `MAX_INTERNAL`).
    internal: VecDeque<Vec<u8>>,
    active: Option<PartWriter>,
    is_ble: bool,
    clipboard: Option<PartWriter>,
    clipboard_turn: bool,
    scratch: Vec<u8>,
    next_seq: u64,
    inbuf: Vec<u8>,
    inpos: usize,
    parts: PartReader,
    in_tx: SyncSender<Inbound>,
    /// Item yang belum terkirim karena saluran masuk penuh.
    stalled: Option<Inbound>,
    last_rx: Instant,
    next_ping: Instant,
    pending_ping: Option<(u32, Instant)>,
    ping_count: u32,
    /// Tenggat penutupan lokal (diisi saat `close()` terlihat).
    closing: Option<Instant>,
    /// `close_notify` sudah diantrekan.
    notified: bool,
    shut_write: bool,
    clean_close: bool,
    peer_eof: bool,
    write_interest: bool,
    closed_sent: bool,
}

impl Drop for Engine {
    /// Jaring pengaman (mis. panik): tandai tertutup, jatuhkan token umur, kabari konsumen.
    fn drop(&mut self) {
        {
            let mut q = lock(&self.shared.q);
            q.closed = true;
            q.high.clear();
            q.normal.clear();
            q.normal_bytes = 0;
        }
        self.lifetime.take();
        if !self.closed_sent {
            let _ = self.in_tx.try_send(Inbound::Closed(io::ErrorKind::Other));
        }
    }
}

fn run(mut e: Engine, mut poll: Poll) {
    let mut events = Events::with_capacity(16);
    let err = loop {
        e.shared.iterations.fetch_add(1, Ordering::Relaxed);
        if let Err(err) = e.step(&poll) {
            break err;
        }
        let timeout = e.timeout(Instant::now());
        match poll.poll(&mut events, timeout) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => break err,
        }
    };
    e.finish(err);
}

impl Engine {
    /// Satu putaran: waktu, layanan I/O, penutupan, minat soket. `Err` = berakhir.
    fn step(&mut self, poll: &Poll) -> io::Result<()> {
        let now = Instant::now();
        self.tick(now)?;
        self.service()?;
        self.check_end(now)?;
        self.sync_interest(poll)
    }

    fn tick(&mut self, now: Instant) -> io::Result<()> {
        if self.closing.is_none() && lock(&self.shared.q).closing {
            self.closing = Some(now + self.shared.cfg.close_grace);
            // Penutupan lokal: konsumen tidak lagi ditunggu.
            if let Some(item) = self.stalled.take() {
                let _ = self.in_tx.try_send(item);
            }
        }
        if let Some(deadline) = self.closing {
            if now >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            return Ok(());
        }
        if now >= self.next_ping {
            self.ping_count = (self.ping_count + 1) % 0xFFFF;
            let n = KEEPALIVE_N_BASE + self.ping_count;
            if let Some((missed, _)) = self.pending_ping.replace((n, now)) {
                self.shared
                    .rtt_sample
                    .store(u64::from(missed) << 32, Ordering::Relaxed);
            }
            self.push_internal(Message::Ping { n });
            self.next_ping = now + self.shared.cfg.keepalive_interval;
        }
        Ok(())
    }

    /// Batas waktu poll dari tenggat terdekat; `None` = tidur sampai Waker/kesiapan.
    fn timeout(&self, now: Instant) -> Option<Duration> {
        let cfg = &self.shared.cfg;
        let mut next: Option<Instant> = None;
        let mut want = |t: Instant| next = Some(next.map_or(t, |n| n.min(t)));
        if let Some(d) = self.closing {
            want(d);
        } else {
            want(self.next_ping);
            if self.stalled.is_none() {
                want(self.last_rx + cfg.dead_after);
            }
        }
        if self.stalled.is_some() {
            want(now + cfg.inbound_retry);
        }
        next.map(|t| t.saturating_duration_since(now))
    }

    fn push_internal(&mut self, m: Message) {
        if self.internal.len() >= MAX_INTERNAL {
            return;
        }
        if let Ok(b) = encode_msg_frame(&m) {
            self.internal
                .push_back(wire_tagged(FrameTag::Msg.as_u8(), &b));
        }
    }

    // -------------------------------------------------------------- I/O

    /// Kerjakan semua yang bisa tanpa memblokir sampai tidak ada kemajuan. Penulisan
    /// SELALU sampai `WouldBlock`/habis; pembacaan sampai `WouldBlock` (soket
    /// edge-triggered) atau saluran masuk penuh.
    fn service(&mut self) -> io::Result<()> {
        loop {
            let mut progress = false;
            progress |= self.retry_stalled()?;
            progress |= self.fill()?;
            progress |= self.drive_close();
            progress |= self.write_out()?;
            let before_read = Instant::now();
            progress |= self.read_in()?;
            if !progress {
                return Ok(());
            }
            // Continuous traffic may never return to poll. Service close
            // requests and keepalives without waiting for a quiet link.
            self.tick(Instant::now())?;
            self.check_end(before_read)?;
        }
    }

    fn write_out(&mut self) -> io::Result<bool> {
        let mut progress = false;
        while self.tls.wants_write() {
            match self.tls.write_tls(&mut self.io) {
                Ok(0) => break,
                Ok(_n) => {
                    #[cfg(test)]
                    if let Some(probe) = self.shared.write_probe.get() {
                        lock(probe).accept(_n, !self.tls.wants_write());
                    }
                    progress = true;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        if self.notified && !self.tls.wants_write() && !self.shut_write {
            self.shut_write = true;
            if let Io::Tcp(s) = &self.io {
                let _ = s.shutdown(std::net::Shutdown::Write);
            }
        }
        Ok(progress)
    }

    fn read_in(&mut self) -> io::Result<bool> {
        let mut progress = false;
        // Return to fill() after a bounded burst, even when the peer
        // continuously sends data. Progress keeps service() draining the
        // edge-triggered socket until WouldBlock, without another poll.
        let mut received = 0;
        for _ in 0..READS_PER_TURN {
            if self.stalled.is_some() || self.peer_done() || !self.tls.wants_read() {
                break;
            }
            match self.tls.read_tls(&mut self.io) {
                Ok(0) => {
                    self.peer_eof = true;
                    progress = true;
                    break;
                }
                Ok(n) => {
                    received += n;
                    self.last_rx = Instant::now();
                    progress = true;
                    if let Err(e) = self.tls.process_new_packets() {
                        // Jebakan 1: alert yang antre harus tertulis sebelum menutup.
                        self.flush_best_effort();
                        return Err(io::Error::new(io::ErrorKind::InvalidData, e));
                    }
                    self.drain_plain()?;
                    if received >= MAX_PART_BYTES {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                // An interrupted read needs another try even without a new
                // readiness edge. Yield to outbound traffic first.
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(true),
                Err(e) => return Err(e),
            }
        }
        // Plaintext yang sudah tersangga di rustls (sebelum spawn, atau setelah
        // saluran masuk kembali lapang) tidak memicu event apa pun: kuras selalu.
        if self.stalled.is_none() {
            progress |= self.drain_plain()?;
        }
        Ok(progress)
    }

    fn peer_done(&self) -> bool {
        self.clean_close || self.peer_eof
    }

    /// Baca plaintext TLS dan pecah menjadi frame (berhenti bila saluran masuk penuh).
    fn drain_plain(&mut self) -> io::Result<bool> {
        let mut progress = false;
        let mut buf = [0u8; 8192];
        while self.stalled.is_none() {
            match self.tls.reader().read(&mut buf) {
                Ok(0) => {
                    self.clean_close = true; // close_notify bersih dari lawan
                    break;
                }
                Ok(n) => {
                    self.inbuf.extend_from_slice(&buf[..n]);
                    progress = true;
                    self.parse()?;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    self.peer_eof = true; // EOF tanpa close_notify
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(progress)
    }

    /// Pecah `inbuf` menjadi frame; berhenti bila saluran masuk penuh (dapat dilanjutkan).
    fn parse(&mut self) -> io::Result<()> {
        while self.stalled.is_none() {
            let avail = &self.inbuf[self.inpos..];
            let Some((len, _)) = avail.split_first_chunk::<4>() else {
                break;
            };
            let len = u32::from_be_bytes(*len) as usize;
            if len == 0 || len > MAX_FRAME_BYTES {
                return Err(invalid("Frame length is out of range"));
            }
            if avail.len() < 4 + len {
                break;
            }
            let payload = avail[4..4 + len].to_vec();
            self.inpos += 4 + len;
            self.dispatch(&payload)?;
        }
        if self.inpos > 0 {
            self.inbuf.drain(..self.inpos);
            self.inpos = 0;
        }
        Ok(())
    }

    fn dispatch(&mut self, payload: &[u8]) -> io::Result<()> {
        let (tag, body) = payload
            .split_first()
            .ok_or_else(|| invalid("Empty frame"))?;
        let item = match FrameTag::try_from(*tag) {
            Ok(FrameTag::Msg) => self.on_msg(decode_msg_frame(body)?),
            Ok(FrameTag::Part) => {
                let part = &self.shared.clip_part;
                let msg = self.parts.push_observed(body, |prefix, total| {
                    if let Some(version) = partial_clip_version(prefix, total) {
                        *lock(part) = Some((version, Instant::now()));
                    }
                })?;
                msg.and_then(|m| self.on_msg(m))
            }
            Ok(_) => {
                let frame = Frame::decode(payload)?;
                if matches!(frame, Frame::Input { .. }) {
                    self.shared.input_seen.store(true, Ordering::Relaxed);
                }
                Some(Inbound::Frame(frame))
            }
            Err(_) => return Err(invalid("Unknown tag")),
        };
        if let Some(i) = item {
            self.deliver(i);
        }
        Ok(())
    }

    /// Keepalive internal ditangani di sini; selebihnya diteruskan.
    fn on_msg(&mut self, m: Message) -> Option<Inbound> {
        match m {
            Message::Ping { n } if n >= KEEPALIVE_N_BASE => {
                self.push_internal(Message::Pong { n });
                None
            }
            Message::Pong { n } if n >= KEEPALIVE_N_BASE => {
                if let Some((_, sent)) = self.pending_ping.filter(|(expected, _)| *expected == n) {
                    self.pending_ping = None;
                    let micros = sent.elapsed().as_micros().clamp(1, u32::MAX as u128);
                    self.shared
                        .rtt_sample
                        .store((u64::from(n) << 32) | (micros as u64), Ordering::Relaxed);
                }
                None
            }
            m => Some(Inbound::Msg(m)),
        }
    }

    fn deliver(&mut self, item: Inbound) {
        match self.in_tx.try_send(item) {
            Ok(()) | Err(TrySendError::Disconnected(_)) => {}
            Err(TrySendError::Full(item)) => {
                // Menutup: konsumen tidak ditunggu, item dibuang.
                if self.closing.is_none() {
                    self.stalled = Some(item);
                }
            }
        }
    }

    fn retry_stalled(&mut self) -> io::Result<bool> {
        let Some(item) = self.stalled.take() else {
            return Ok(false);
        };
        match self.in_tx.try_send(item) {
            Ok(()) | Err(TrySendError::Disconnected(_)) => {}
            Err(TrySendError::Full(item)) => {
                self.stalled = Some(item);
                return Ok(false);
            }
        }
        // Lambatnya konsumen bukan matinya lawan.
        self.last_rx = Instant::now();
        self.parse()?;
        Ok(true)
    }

    // -------------------------------------------------------------- keluar

    /// Isi plaintext ke rustls hanya bila buffer keluarnya kosong (anggaran D-04).
    fn fill(&mut self) -> io::Result<bool> {
        if self.tls.wants_write() || self.notified {
            return Ok(false);
        }
        if let Io::Generic(io) = &mut self.io {
            if !io.can_start_record() {
                return Ok(false);
            }
        }
        let mut buf = std::mem::take(&mut self.scratch);
        buf.clear();
        while let Some(w) = self.internal.pop_front() {
            buf.extend_from_slice(&w);
        }
        self.take_high(&mut buf);
        if buf.is_empty() {
            if let Some(w) = self.next_normal() {
                buf = w;
            }
        }
        if buf.is_empty() {
            self.scratch = buf;
            return Ok(false);
        }
        let r = self.tls.writer().write_all(&buf);
        buf.clear();
        self.scratch = buf;
        r?;
        Ok(true)
    }

    /// Ambil frame tinggi berurutan (digabung sampai `BATCH_BYTES`) ke `buf`.
    fn take_high(&mut self, buf: &mut Vec<u8>) {
        let mut q = lock(&self.shared.q);
        // Leave space for the final input frame and TLS overhead inside
        // the BLE control window, even with a partial grant outstanding.
        let limit = if self.is_ble { 896 } else { BATCH_BYTES };
        while buf.len() < limit {
            match q.high.pop_front() {
                Some(High::Wire(w)) => {
                    #[cfg(test)]
                    if let Some(probe) = self.shared.write_probe.get() {
                        lock(probe).batch();
                    }
                    buf.extend_from_slice(&w);
                }
                Some(High::Input {
                    lease,
                    input,
                    #[cfg(feature = "dev-hooks")]
                    trace,
                    #[cfg(feature = "dev-hooks")]
                    coalesce,
                    ..
                }) => {
                    self.next_seq += 1;
                    #[cfg(feature = "dev-hooks")]
                    if let Some(trace) = trace {
                        trace.log.record_v2(
                            Some(lease),
                            if coalesce { "mux" } else { "mux_entry" },
                            self.next_seq,
                            (trace.first, trace.last, trace.count),
                            Duration::ZERO,
                        );
                    }
                    let f = Frame::Input {
                        id: lease,
                        seq: self.next_seq,
                        event: input,
                    };
                    buf.extend_from_slice(&wire_payload(&f.encode()));
                }
                None => break,
            }
        }
    }

    fn take_part(writer: &mut Option<PartWriter>) -> Option<Vec<u8>> {
        match writer.as_mut()?.next() {
            Some(p) => Some(wire_tagged(FrameTag::Part.as_u8(), &p)),
            None => {
                *writer = None;
                None
            }
        }
    }

    /// Potongan `Part` aktif berikutnya, atau awal pesan normal berikutnya.
    fn next_normal(&mut self) -> Option<Vec<u8>> {
        loop {
            // Alternate long manifests with text so the clipboard fetch
            // continues to see progress even on a slow radio.
            if std::mem::take(&mut self.clipboard_turn) {
                if let Some(part) = Self::take_part(&mut self.clipboard) {
                    return Some(part);
                }
            }
            if let Some(part) = Self::take_part(&mut self.active) {
                self.clipboard_turn = self.clipboard.is_some();
                return Some(part);
            }
            // Only a transfer at the head of the FIFO may interrupt BLE
            // clipboard text. Keep each transfer in order, including a
            // multipart manifest. PartReader supports four stream IDs and
            // we use at most two. High priority still runs before each Part.
            let item = {
                let mut q = lock(&self.shared.q);
                if self.clipboard.is_some()
                    && !matches!(q.normal.front(), Some((NormalKind::Transfer, _)))
                {
                    drop(q);
                    if let Some(part) = Self::take_part(&mut self.clipboard) {
                        return Some(part);
                    }
                    continue;
                }
                let item = q.normal.pop_front();
                if let Some((_, i)) = &item {
                    q.normal_bytes = q.normal_bytes.saturating_sub(i.size());
                }
                item
            };
            match item? {
                (_, Normal::Inline(w)) => {
                    self.clipboard_turn = self.clipboard.is_some();
                    return Some(w);
                }
                (NormalKind::Text, Normal::Parts(w)) if self.is_ble => self.clipboard = Some(w),
                (_, Normal::Parts(w)) => self.active = Some(w),
            }
        }
    }

    fn queues_empty(&self) -> bool {
        let q = lock(&self.shared.q);
        q.high.is_empty() && q.normal.is_empty()
    }

    /// Penutupan lokal: setelah semuanya terkuras dan tertulis, antrekan `close_notify`.
    fn drive_close(&mut self) -> bool {
        if self.closing.is_none()
            || self.notified
            || !self.internal.is_empty()
            || self.active.is_some()
            || self.clipboard.is_some()
            || self.tls.wants_write()
            || !self.queues_empty()
        {
            return false;
        }
        self.tls.send_close_notify();
        self.notified = true;
        true
    }

    /// Penutupan lokal selesai: `close_notify` terkirim dan lawan sudah menutup.
    fn check_end(&self, poll_woke_at: Instant) -> io::Result<()> {
        if self.stalled.is_some() {
            return Ok(());
        }
        if self.closing.is_some() && self.notified && !self.tls.wants_write() && self.peer_done() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        if self.clean_close {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        if self.peer_eof {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        // Sesudah poll, baca dulu byte yang sudah tersedia sebelum menilai peer mati.
        if self.closing.is_none()
            && poll_woke_at.saturating_duration_since(self.last_rx) >= self.shared.cfg.dead_after
        {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }

    /// Daftarkan ulang minat WRITABLE soket hanya selama penulisan tertahan.
    fn sync_interest(&mut self, poll: &Poll) -> io::Result<()> {
        if let Io::Tcp(s) = &mut self.io {
            let want = self.tls.wants_write();
            if want != self.write_interest {
                let interest = if want {
                    Interest::READABLE | Interest::WRITABLE
                } else {
                    Interest::READABLE
                };
                poll.registry().reregister(s, TCP, interest)?;
                self.write_interest = want;
            }
        }
        Ok(())
    }

    /// Tulis TLS keluar (alert, `close_notify`) sebisanya tanpa memblokir.
    fn flush_best_effort(&mut self) {
        while self.tls.wants_write() {
            match self.tls.write_tls(&mut self.io) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    }

    /// Urutan akhir: buang antrean, kirim alert/close_notify, jatuhkan token umur,
    /// tutup I/O, baru kirim `Closed` (tepat sekali).
    fn finish(&mut self, err: io::Error) {
        let mut kind = err.kind();
        if self.closing.is_some() && kind != io::ErrorKind::InvalidData {
            kind = io::ErrorKind::NotConnected;
        }
        {
            let mut q = lock(&self.shared.q);
            q.closed = true;
            q.high.clear();
            q.normal.clear();
            q.normal_bytes = 0;
        }
        if !self.notified && !self.peer_eof {
            self.tls.send_close_notify();
        }
        self.flush_best_effort();
        self.lifetime.take();
        match &mut self.io {
            Io::Tcp(s) => {
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
            Io::Generic(g) => g.shutdown(),
        }
        self.closed_sent = true;
        // Tidak memblokir selamanya: coba sampai `close_grace`, lalu menyerah bila konsumen
        // tak pernah menguras (Closed tidak terkirim; Receiver tetap terputus saat mux selesai).
        let end = Instant::now() + self.shared.cfg.close_grace;
        let mut item = Inbound::Closed(kind);
        loop {
            match self.in_tx.try_send(item) {
                Ok(()) | Err(TrySendError::Disconnected(_)) => break,
                Err(TrySendError::Full(i)) => {
                    if Instant::now() >= end {
                        break;
                    }
                    item = i;
                    std::thread::sleep(self.shared.cfg.inbound_retry);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
