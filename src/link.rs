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
//! normal berikutnya. Isi plaintext ke `rustls` HANYA bila `!wants_write()`,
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
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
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
    normal: VecDeque<Normal>,
    normal_bytes: usize,
    closing: bool,
    closed: bool,
}

struct Shared {
    q: Mutex<Queues>,
    waker: Arc<Waker>,
    iterations: AtomicU64,
    // The loopback test counts encrypted writes accepted by the socket.
    // SO_SNDBUF plus FIONREAD can miss in-flight data on Linux and Windows.
    #[cfg(test)]
    written: AtomicU64,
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

    fn push_normal(&self, item: Normal) -> Result<(), SendError> {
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
        q.normal.push_back(item);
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
            written: AtomicU64::new(0),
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
            scratch: Vec::new(),
            next_seq: 0,
            inbuf: Vec::new(),
            inpos: 0,
            parts: PartReader::new(),
            in_tx,
            stalled: None,
            last_rx: now,
            next_ping: now + cfg.keepalive_interval,
            ping_count: 0,
            closing: None,
            notified: false,
            shut_write: false,
            clean_close: false,
            peer_eof: false,
            write_interest: false,
            closed_sent: false,
        };
        std::thread::Builder::new()
            .name("tetituts-mux".into())
            .spawn(move || run(engine, poll))?;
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
                Ok(writer) => sh.push_normal(Normal::Parts(writer)),
                Err(_) => self.reject(),
            };
        }
        if data.len() > MAX_INLINE_MSG_BYTES {
            return self.reject();
        }
        let wire = wire_tagged(FrameTag::Msg.as_u8(), &data);
        match priority {
            Priority::High => sh.push_high_wire(wire),
            Priority::Normal => sh.push_normal(Normal::Inline(wire)),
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

    /// Jumlah putaran loop mux (untuk tes idle: tidak boleh berputar saat diam).
    pub fn loop_iterations(&self) -> u64 {
        self.shared().iterations.load(Ordering::Relaxed)
    }

    /// Jumlah pesan yang dibuang `send_msg` karena tak dapat dienkode (bug pemanggil).
    pub fn rejected_msgs(&self) -> u64 {
        self.shared().rejected.load(Ordering::Relaxed)
    }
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
            self.push_internal(Message::Ping {
                n: KEEPALIVE_N_BASE + self.ping_count,
            });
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
            progress |= self.read_in()?;
            if !progress {
                return Ok(());
            }
        }
    }

    fn write_out(&mut self) -> io::Result<bool> {
        let mut progress = false;
        while self.tls.wants_write() {
            match self.tls.write_tls(&mut self.io) {
                Ok(0) => break,
                Ok(_n) => {
                    #[cfg(test)]
                    self.shared.written.fetch_add(_n as u64, Ordering::SeqCst);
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
        while self.stalled.is_none() && !self.peer_done() && self.tls.wants_read() {
            match self.tls.read_tls(&mut self.io) {
                Ok(0) => {
                    self.peer_eof = true;
                    progress = true;
                    break;
                }
                Ok(_) => {
                    self.last_rx = Instant::now();
                    progress = true;
                    if let Err(e) = self.tls.process_new_packets() {
                        // Jebakan 1: alert yang antre harus tertulis sebelum menutup.
                        self.flush_best_effort();
                        return Err(io::Error::new(io::ErrorKind::InvalidData, e));
                    }
                    self.drain_plain()?;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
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
            Ok(FrameTag::Part) => match self.parts.push(body)? {
                Some(m) => self.on_msg(m),
                None => None,
            },
            Ok(_) => Some(Inbound::Frame(Frame::decode(payload)?)),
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
            Message::Pong { n } if n >= KEEPALIVE_N_BASE => None,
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
        while buf.len() < BATCH_BYTES {
            match q.high.pop_front() {
                Some(High::Wire(w)) => buf.extend_from_slice(&w),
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

    /// Potongan `Part` aktif berikutnya, atau awal pesan normal berikutnya.
    fn next_normal(&mut self) -> Option<Vec<u8>> {
        loop {
            if let Some(w) = self.active.as_mut() {
                match w.next() {
                    Some(p) => return Some(wire_tagged(FrameTag::Part.as_u8(), &p)),
                    None => self.active = None,
                }
            }
            let item = {
                let mut q = lock(&self.shared.q);
                let item = q.normal.pop_front();
                if let Some(i) = &item {
                    q.normal_bytes = q.normal_bytes.saturating_sub(i.size());
                }
                item
            };
            match item? {
                Normal::Inline(w) => return Some(w),
                Normal::Parts(w) => self.active = Some(w),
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
mod tests {
    use super::*;
    use crate::lease::Control;
    use crate::proto::{encode_part, LeasePurpose};
    use crate::testkit::net::nb_connection_pair;
    use crate::testkit::ws12::{
        clip, ping, sndbuf_of, tcp_nb_pair, wait_stalled, wait_until, RawPeer, Seen,
    };
    use crate::testkit::{CutKind, DuplexOpts};
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::RecvTimeoutError;

    const T: Duration = Duration::from_secs(10);

    struct Side {
        h: MuxHandle,
        rx: Receiver<Inbound>,
    }

    fn side(conn: NbConnection, cfg: MuxConfig) -> Side {
        let (h, rx) = Mux::spawn(conn, cfg).expect("spawn");
        Side { h, rx }
    }

    fn pair(opts: DuplexOpts, ca: MuxConfig, cb: MuxConfig) -> (Side, Side) {
        let p = nb_connection_pair(opts).expect("pasangan");
        (side(p.client, ca), side(p.server, cb))
    }

    fn pair_h(
        opts: DuplexOpts,
        ca: MuxConfig,
        cb: MuxConfig,
    ) -> (Side, Side, crate::testkit::DuplexHandle) {
        let p = nb_connection_pair(opts).expect("pasangan");
        (side(p.client, ca), side(p.server, cb), p.handle)
    }

    fn next(s: &Side) -> Inbound {
        s.rx.recv_timeout(T).expect("tenggat menunggu Inbound")
    }

    fn next_msg(s: &Side) -> Message {
        match next(s) {
            Inbound::Msg(m) => m,
            other => panic!("diharapkan Msg, dapat {other:?}"),
        }
    }

    fn wait_closed(s: &Side) -> io::ErrorKind {
        let end = Instant::now() + T;
        loop {
            match s
                .rx
                .recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                Ok(Inbound::Closed(k)) => return k,
                Ok(_) => {}
                Err(e) => panic!("tidak ada Closed: {e:?}"),
            }
        }
    }

    fn lease_id() -> SessionId {
        [7; 16]
    }

    fn result_msg(n: u64) -> Message {
        Message::ClipResult {
            version: n,
            applied: true,
        }
    }

    /// Raw peer + mux di sisi klien; tautan sempit supaya mudah dibuat macet.
    fn stalled_setup(
        cfg: MuxConfig,
    ) -> (
        MuxHandle,
        Receiver<Inbound>,
        RawPeer,
        crate::testkit::DuplexHandle,
    ) {
        let p = nb_connection_pair(DuplexOpts {
            capacity: 4096,
            ..DuplexOpts::default()
        })
        .unwrap();
        let (h, rx) = Mux::spawn(p.client, cfg).unwrap();
        let raw = RawPeer::new(p.server);
        // Pesan besar: mengisi penyangga dan buffer TLS lalu macet (lawan tidak membaca).
        h.send_msg(clip(1, 100_000)).unwrap();
        assert!(
            wait_stalled(&p.handle, Duration::from_millis(60), T),
            "tautan tidak macet"
        );
        (h, rx, raw, p.handle)
    }

    fn inputs(raw: &RawPeer) -> Vec<(u64, Input)> {
        raw.seen
            .iter()
            .filter_map(|s| match s {
                Seen::Frame(Frame::Input { seq, event, .. }) => Some((*seq, *event)),
                _ => None,
            })
            .collect()
    }

    #[cfg(feature = "dev-hooks")]
    #[test]
    fn lifecycle_diagnostic_mux_links_merged_captures_to_wire_seq() {
        let tmp = crate::testkit::TempDir::new("mux-trace");
        let path = tmp.path().join("latency");
        let log = Arc::new(crate::engine::control::LatencyLog::open(&path).unwrap());
        let (h, _rx, mut raw, _) = stalled_setup(MuxConfig::default());
        for n in 4..=6 {
            h.send_traced_input(
                lease_id(),
                Input::Motion { dx: 1, dy: 0 },
                false,
                InputTrace {
                    log: log.clone(),
                    first: n,
                    last: n,
                    count: 1,
                },
            )
            .unwrap();
        }
        raw.pump_until_quiet(Duration::from_millis(150), T);
        assert_eq!(inputs(&raw), vec![(1, Input::Motion { dx: 3, dy: 0 })]);
        let rows = std::fs::read_to_string(path).unwrap();
        let fields: Vec<_> = rows.split_whitespace().collect();
        assert_eq!(fields[0], "v2");
        assert_eq!(&fields[4..], &["mux", "1", "4", "6", "3"]);
    }

    // ------------------------------------------------------------ (a) memori

    #[test]
    fn prioritas_tinggi_mendahului_normal_dan_fifo_normal() {
        let (h, _rx, mut raw, _d) = stalled_setup(MuxConfig::default());
        for n in 0..3 {
            h.send_msg(result_msg(n)).unwrap();
        }
        h.send_msg(ping(1)).unwrap();
        h.send_frame(Frame::Grant { id: lease_id() }).unwrap();
        h.send_msg(Message::LeaseRequest {
            purpose: LeasePurpose::Focus,
        })
        .unwrap();
        raw.pump_until_quiet(Duration::from_millis(150), T);

        let pos = |f: &dyn Fn(&Seen) -> bool| raw.seen.iter().position(f).expect("ada");
        let big = pos(&|s| matches!(s, Seen::Assembled(Message::ClipData { .. })));
        let p_ping = pos(&|s| matches!(s, Seen::Msg(Message::Ping { .. })));
        let p_grant = pos(&|s| matches!(s, Seen::Frame(Frame::Grant { .. })));
        let p_req = pos(&|s| matches!(s, Seen::Msg(Message::LeaseRequest { .. })));
        let first_result = pos(&|s| matches!(s, Seen::Msg(Message::ClipResult { .. })));
        assert!(
            p_ping < p_grant && p_grant < p_req,
            "FIFO di antrean tinggi"
        );
        assert!(
            p_req < big,
            "frame tinggi harus mendahului akhir pesan besar"
        );
        assert!(
            big < first_result,
            "pesan normal menunggu aliran Part selesai"
        );
        let results: Vec<u64> = raw
            .seen
            .iter()
            .filter_map(|s| match s {
                Seen::Msg(Message::ClipResult { version, .. }) => Some(*version),
                _ => None,
            })
            .collect();
        assert_eq!(results, vec![0, 1, 2], "FIFO antrean normal");
        // Anggaran: di depan frame tinggi paling banyak satu Part (+ penyangga lapisan bawah).
        let parts_before = raw.seen[..p_ping]
            .iter()
            .filter(|s| matches!(s, Seen::Part { .. }))
            .count();
        assert!(
            parts_before <= 2,
            "{parts_before} Part di depan frame tinggi"
        );
    }

    #[test]
    fn penggabungan_input_tidak_melintasi_frame_lain() {
        let (h, _rx, mut raw, _d) = stalled_setup(MuxConfig::default());
        let l = lease_id();
        let m = [9; 16];
        let mv = |x: u16| Input::MoveTo {
            monitor: 0,
            x,
            y: x,
        };
        for x in 1..=3 {
            h.send_input(l, mv(x)).unwrap(); // -> satu MoveTo(3,3)
        }
        h.send_input(l, Input::Down(Control::Key(4))).unwrap();
        h.send_input(l, mv(9)).unwrap();
        h.send_input(l, Input::Motion { dx: 1, dy: 2 }).unwrap();
        h.send_input(l, Input::Motion { dx: 3, dy: 4 }).unwrap(); // -> (4,6)
        h.send_input(l, Input::Scroll { dx: 0, dy: 1 }).unwrap();
        h.send_input(
            l,
            Input::Motion {
                dx: i32::MAX,
                dy: i32::MIN,
            },
        )
        .unwrap();
        h.send_input(l, Input::Motion { dx: 5, dy: -5 }).unwrap(); // saturasi
        h.send_input(m, Input::Motion { dx: 1, dy: 1 }).unwrap(); // lease lain: tidak digabung
        h.send_input(l, Input::Up(Control::Key(4))).unwrap();
        raw.pump_until_quiet(Duration::from_millis(150), T);
        let got = inputs(&raw);
        let events: Vec<Input> = got.iter().map(|(_, e)| *e).collect();
        assert_eq!(
            events,
            vec![
                mv(3),
                Input::Down(Control::Key(4)),
                mv(9),
                Input::Motion { dx: 4, dy: 6 },
                Input::Scroll { dx: 0, dy: 1 },
                Input::Motion {
                    dx: i32::MAX,
                    dy: i32::MIN
                },
                Input::Motion { dx: 1, dy: 1 },
                Input::Up(Control::Key(4)),
            ]
        );
        let seqs: Vec<u64> = got.iter().map(|(s, _)| *s).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]), "seq naik: {seqs:?}");
    }

    #[test]
    fn posisi_masuk_tidak_digabung_dengan_gerakan_setelahnya() {
        let (h, _rx, mut raw, _d) = stalled_setup(MuxConfig::default());
        let lease = lease_id();
        let position = |x| Input::MoveTo {
            monitor: 0,
            x,
            y: 512,
        };
        h.send_input(lease, position(400)).unwrap();
        h.send_entry_input(lease, position(u16::MAX)).unwrap();
        h.send_input(lease, position(65000)).unwrap();
        h.send_input(lease, position(64000)).unwrap();
        raw.pump_until_quiet(Duration::from_millis(150), T);
        let frames = inputs(&raw);
        let events: Vec<_> = frames.iter().map(|(_, input)| *input).collect();
        assert_eq!(events, [position(400), position(u16::MAX), position(64000)]);
        assert!(frames.windows(2).all(|pair| pair[0].0 < pair[1].0));
    }

    #[test]
    fn overflow_antrean_tinggi_tidak_memblokir_dan_tidak_menghilangkan() {
        let cfg = MuxConfig {
            high_queue: 4,
            ..MuxConfig::default()
        };
        let (h, _rx, mut raw, _d) = stalled_setup(cfg);
        let l = lease_id();
        let mv = |x: u16| Input::MoveTo {
            monitor: 0,
            x,
            y: 0,
        };
        let t0 = Instant::now();
        // gerak yang tak dapat digabung (selang-seling) memenuhi antrean
        h.send_input(l, mv(1)).unwrap();
        h.send_input(l, Input::Motion { dx: 1, dy: 0 }).unwrap();
        h.send_input(l, mv(2)).unwrap();
        h.send_input(l, Input::Motion { dx: 2, dy: 0 }).unwrap();
        // penuh: tekan/lepas/frame tinggi lain -> Overflow
        assert_eq!(
            h.send_input(l, Input::Up(Control::Key(4))),
            Err(SendError::Overflow)
        );
        assert_eq!(
            h.send_input(l, Input::Down(Control::Button(1))),
            Err(SendError::Overflow)
        );
        assert_eq!(h.send_msg(ping(3)), Err(SendError::Overflow));
        assert_eq!(
            h.send_frame(Frame::Grant { id: l }),
            Err(SendError::Overflow)
        );
        // yang dapat digabung dengan ekor tetap masuk walau penuh
        h.send_input(l, Input::Motion { dx: 3, dy: 0 }).unwrap();
        // antrean normal tidak terpengaruh
        h.send_msg(result_msg(9)).unwrap();
        assert!(
            t0.elapsed() < Duration::from_secs(5),
            "ada panggilan memblokir"
        );
        raw.pump_until_quiet(Duration::from_millis(150), T);
        let events: Vec<Input> = inputs(&raw).into_iter().map(|(_, e)| e).collect();
        assert_eq!(
            events,
            vec![
                mv(1),
                Input::Motion { dx: 1, dy: 0 },
                mv(2),
                Input::Motion { dx: 5, dy: 0 }
            ]
        );
        assert_eq!(
            raw.count(|s| matches!(s, Seen::Msg(Message::Ping { .. }))),
            0
        );
    }

    #[test]
    fn backpressure_normal_dan_lawan_berhenti_membaca_tanpa_kehilangan() {
        let cfg = MuxConfig {
            normal_queue: 3,
            ..MuxConfig::default()
        };
        let (h, _rx, mut raw, _d) = stalled_setup(cfg);
        let t0 = Instant::now();
        let mut accepted = Vec::new();
        let mut refused = None;
        for n in 0..50 {
            match h.send_msg(result_msg(n)) {
                Ok(()) => accepted.push(n),
                Err(e) => {
                    refused = Some(e);
                    break;
                }
            }
        }
        assert_eq!(refused, Some(SendError::Backpressure));
        assert_eq!(accepted, vec![0, 1, 2]);
        // frame tinggi tetap diterima (antrean tinggi tidak ikut penuh)
        h.send_msg(ping(7)).unwrap();
        assert!(
            t0.elapsed() < Duration::from_secs(5),
            "ada panggilan memblokir"
        );
        // lawan lanjut membaca: semua yang diterima tiba, berurutan, tidak ada tambahan
        raw.pump_until_quiet(Duration::from_millis(150), T);
        let results: Vec<u64> = raw
            .seen
            .iter()
            .filter_map(|s| match s {
                Seen::Msg(Message::ClipResult { version, .. }) => Some(*version),
                _ => None,
            })
            .collect();
        assert_eq!(results, accepted);
        assert_eq!(
            raw.count(|s| matches!(s, Seen::Msg(Message::Ping { n: 7 }))),
            1
        );
        assert_eq!(raw.count(|s| matches!(s, Seen::Assembled(_))), 1);
        // setelah lapang, kirim diterima lagi
        h.send_msg(result_msg(99)).unwrap();
    }

    #[test]
    fn perakitan_part_berbagai_ukuran_dan_pesan_tak_terenkode_dibuang() {
        let small_parts = MuxConfig {
            part_bytes: 1000,
            ..MuxConfig::default()
        };
        let (a, b) = pair(DuplexOpts::default(), small_parts, MuxConfig::default());
        for (i, len) in [16 * 1024, 16 * 1024 + 1, 100_000, 1024 * 1024]
            .into_iter()
            .enumerate()
        {
            let m = clip(i as u64 + 1, len);
            a.h.send_msg(m.clone()).unwrap();
            assert_eq!(next_msg(&b), m, "ukuran {len}");
        }
        // melanggar batas bidang (teks > 1 MiB): dibuang dan dihitung, mux tetap hidup
        assert_eq!(a.h.rejected_msgs(), 0);
        a.h.send_msg(clip(9, 1024 * 1024 + 1)).unwrap();
        assert_eq!(a.h.rejected_msgs(), 1);
        let ok = clip(10, 40_000);
        a.h.send_msg(ok.clone()).unwrap();
        assert_eq!(next_msg(&b), ok);
    }

    #[test]
    fn pelanggaran_protokol_menutup_koneksi() {
        let part_gap = {
            // aliran baru yang indeksnya bukan 0
            let mut p = vec![FrameTag::Part.as_u8()];
            p.extend(encode_part(5, 1, 100, &[1; 10]).unwrap());
            p
        };
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("Unknown tag", {
                let mut v = 1u32.to_be_bytes().to_vec();
                v.push(99);
                v
            }),
            ("panjang nol", 0u32.to_be_bytes().to_vec()),
            ("panjang > 64 KiB", 70_000u32.to_be_bytes().to_vec()),
            ("Msg > 16 KiB", {
                let mut v = (17_000u32 + 1).to_be_bytes().to_vec();
                v.push(FrameTag::Msg.as_u8());
                v.extend(vec![0u8; 17_000]);
                v
            }),
            ("Msg sampah", {
                let mut v = 3u32.to_be_bytes().to_vec();
                v.extend([FrameTag::Msg.as_u8(), 255, 255]);
                v
            }),
            ("Part melompat", {
                let mut v = (part_gap.len() as u32).to_be_bytes().to_vec();
                v.extend(part_gap);
                v
            }),
            ("Challenge salah panjang", {
                let mut v = 5u32.to_be_bytes().to_vec();
                v.extend([FrameTag::Challenge.as_u8(), 1, 2, 3, 4]);
                v
            }),
        ];
        for (name, bytes) in cases {
            let p = nb_connection_pair(DuplexOpts::default()).unwrap();
            let s = side(p.client, MuxConfig::default());
            let mut raw = RawPeer::new(p.server);
            let binding = s.h.binding();
            assert!(binding.is_alive());
            // bytes mentah, tanpa pembungkus panjang tambahan
            raw.conn.tls.writer().write_all(&bytes).unwrap();
            raw.pump();
            assert_eq!(wait_closed(&s), io::ErrorKind::InvalidData, "{name}");
            assert!(!binding.is_alive(), "{name}: token umur masih hidup");
            assert_eq!(
                s.h.send_msg(result_msg(1)),
                Err(SendError::Closed),
                "{name}"
            );
            // lawan melihat penutupan (close_notify) tanpa panik
            assert!(
                raw.pump_while(T, |r| r.clean_close || r.error.is_some()),
                "{name}: lawan tidak melihat penutupan"
            );
        }
    }

    #[test]
    fn tutup_bersih_kind_tepat_sekali_dan_token_jatuh() {
        let (a, b) = pair(
            DuplexOpts::default(),
            MuxConfig::default(),
            MuxConfig::default(),
        );
        let (ba, bb) = (a.h.binding(), b.h.binding());
        a.h.send_msg(clip(1, 10)).unwrap();
        next_msg(&b);
        a.h.close();
        assert_eq!(wait_closed(&b), io::ErrorKind::ConnectionAborted);
        assert_eq!(wait_closed(&a), io::ErrorKind::NotConnected);
        assert!(!ba.is_alive() && !bb.is_alive());
        // tepat sekali: setelah Closed saluran terputus, tidak ada item lagi
        for s in [&a, &b] {
            assert_eq!(
                s.rx.recv_timeout(Duration::from_millis(300)).unwrap_err(),
                RecvTimeoutError::Disconnected
            );
            assert_eq!(s.h.send_msg(clip(2, 10)), Err(SendError::Closed));
            assert_eq!(
                s.h.send_frame(Frame::Grant { id: [0; 16] }),
                Err(SendError::Closed)
            );
            assert_eq!(
                s.h.send_input(lease_id(), Input::Motion { dx: 1, dy: 1 }),
                Err(SendError::Closed)
            );
        }
    }

    #[test]
    fn close_menguras_antrean_dan_drop_handle_terakhir_menutup() {
        let (a, b) = pair(
            DuplexOpts::default(),
            MuxConfig::default(),
            MuxConfig::default(),
        );
        for n in 0..50 {
            a.h.send_msg(result_msg(n)).unwrap();
        }
        let big = clip(77, 200_000);
        a.h.send_msg(big.clone()).unwrap();
        a.h.close();
        for n in 0..50 {
            assert_eq!(next_msg(&b), result_msg(n));
        }
        assert_eq!(next_msg(&b), big);
        assert_eq!(wait_closed(&b), io::ErrorKind::ConnectionAborted);

        // handle terakhir dijatuhkan = close; klon yang tersisa menjaga mux tetap hidup
        let (c, d) = pair(
            DuplexOpts::default(),
            MuxConfig::default(),
            MuxConfig::default(),
        );
        let Side { h, rx } = c;
        let h2 = h.clone();
        drop(h);
        h2.send_msg(result_msg(1)).unwrap();
        assert_eq!(next_msg(&d), result_msg(1));
        drop(h2);
        assert_eq!(wait_closed(&d), io::ErrorKind::ConnectionAborted);
        drop(rx);
    }

    #[test]
    fn eof_tanpa_close_notify_dilaporkan_unexpected_eof() {
        let p = nb_connection_pair(DuplexOpts::default()).unwrap();
        let s = side(p.client, MuxConfig::default());
        let mut raw = RawPeer::new(p.server);
        raw.send_msg(&result_msg(5));
        if let NbIo::Generic(io) = &mut raw.conn.io {
            io.shutdown();
        }
        // pesan yang sudah tiba tetap dikirim sebelum Closed (jebakan 3)
        assert_eq!(next_msg(&s), result_msg(5));
        assert_eq!(wait_closed(&s), io::ErrorKind::UnexpectedEof);
        assert!(!s.h.binding().is_alive());
    }

    #[test]
    fn keepalive_mati_melapor_timed_out_dan_menjatuhkan_token() {
        let cfg = MuxConfig {
            keepalive_interval: Duration::from_millis(40),
            dead_after: Duration::from_millis(300),
            ..MuxConfig::default()
        };
        let p = nb_connection_pair(DuplexOpts::default()).unwrap();
        let s = side(p.client, cfg);
        let mut raw = RawPeer::new(p.server); // tidak pernah membalas
        let t0 = Instant::now();
        assert_eq!(wait_closed(&s), io::ErrorKind::TimedOut);
        let took = t0.elapsed();
        assert!(
            took >= Duration::from_millis(250) && took < Duration::from_secs(3),
            "mati setelah {took:?}"
        );
        assert!(!s.h.binding().is_alive());
        raw.pump_until_quiet(Duration::from_millis(50), T);
        let pings: Vec<u32> = raw
            .seen
            .iter()
            .filter_map(|s| match s {
                Seen::Msg(Message::Ping { n }) => Some(*n),
                _ => None,
            })
            .collect();
        assert!(pings.len() >= 3, "keepalive terkirim berkala: {pings:?}");
        assert!(pings.iter().all(|n| *n >= KEEPALIVE_N_BASE));
    }

    #[test]
    fn keepalive_reads_queued_data_before_reporting_idle_timeout() {
        let p = nb_connection_pair(DuplexOpts::default()).unwrap();
        let mut raw = RawPeer::new(p.server);
        raw.send_msg(&Message::Pong {
            n: KEEPALIVE_N_BASE,
        });
        raw.send_msg(&result_msg(7));
        // Byte sudah tiba sebelum thread mux mulai. Tenggat yang amat pendek
        // memastikan pengiriman ke konsumen tetap didahulukan saat mux terlambat.
        let cfg = MuxConfig {
            keepalive_interval: Duration::from_nanos(1),
            dead_after: Duration::from_nanos(2),
            ..MuxConfig::default()
        };
        let s = side(p.client, cfg);
        assert_eq!(next_msg(&s), result_msg(7));
        assert_eq!(wait_closed(&s), io::ErrorKind::TimedOut);
    }

    #[test]
    fn keepalive_menjaga_koneksi_idle_hidup_tanpa_bocor_ke_inbound() {
        let cfg = MuxConfig {
            keepalive_interval: Duration::from_millis(40),
            dead_after: Duration::from_secs(1),
            ..MuxConfig::default()
        };
        let (a, b) = pair(DuplexOpts::default(), cfg.clone(), cfg);
        for s in [&a, &b] {
            let received = s.rx.recv_timeout(Duration::from_millis(1200));
            assert!(
                matches!(received, Err(RecvTimeoutError::Timeout)),
                "keepalive tidak boleh muncul di Inbound dan tidak boleh mati: {received:?}"
            );
        }
        assert!(a.h.binding().is_alive() && b.h.binding().is_alive());
        a.h.send_msg(clip(1, 10)).unwrap();
        assert_eq!(next_msg(&b), clip(1, 10));
    }

    #[test]
    fn ping_reservasi_dijawab_pong_dan_ping_biasa_diteruskan_tanpa_jawaban() {
        let p = nb_connection_pair(DuplexOpts::default()).unwrap();
        let s = side(p.client, MuxConfig::default());
        let mut raw = RawPeer::new(p.server);
        raw.send_msg(&Message::Ping {
            n: KEEPALIVE_N_BASE + 7,
        });
        assert!(
            raw.pump_while(T, |r| r.seen.contains(&Seen::Msg(Message::Pong {
                n: KEEPALIVE_N_BASE + 7
            })))
        );
        raw.send_msg(&Message::Pong {
            n: KEEPALIVE_N_BASE + 8,
        });
        raw.send_msg(&ping(5));
        assert_eq!(next_msg(&s), ping(5), "hanya Ping biasa yang diteruskan");
        raw.pump_until_quiet(Duration::from_millis(100), T);
        assert_eq!(
            raw.count(|x| matches!(x, Seen::Msg(Message::Pong { n: 5 }))),
            0
        );
        assert!(matches!(
            s.rx.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        ));
    }

    #[test]
    fn saluran_masuk_berbatas_tidak_membuang_dan_tidak_polling_sibuk() {
        let cfg = MuxConfig {
            inbound_capacity: 2,
            ..MuxConfig::default()
        };
        let (a, b) = pair(DuplexOpts::default(), MuxConfig::default(), cfg);
        for n in 0..40 {
            a.h.send_msg(result_msg(n)).unwrap();
        }
        // konsumen tidak membaca: mux B berhenti membaca, tetapi tidak berputar sibuk
        std::thread::sleep(Duration::from_millis(150));
        let i0 = b.h.loop_iterations();
        std::thread::sleep(Duration::from_millis(300));
        let spun = b.h.loop_iterations() - i0;
        assert!(
            spun < 150,
            "berputar {spun} kali selama saluran masuk penuh"
        );
        for n in 0..40 {
            assert_eq!(next_msg(&b), result_msg(n), "kehilangan/urutan di {n}");
        }
        // lapang lagi: kembali tidur sampai Waker
        std::thread::sleep(Duration::from_millis(100));
        let (i1, j1) = (a.h.loop_iterations(), b.h.loop_iterations());
        std::thread::sleep(Duration::from_millis(400));
        assert!(a.h.loop_iterations() - i1 <= 5);
        assert!(b.h.loop_iterations() - j1 <= 5);
    }

    #[test]
    fn idle_tidak_berputar() {
        let (a, b) = pair(
            DuplexOpts::default(),
            MuxConfig::default(),
            MuxConfig::default(),
        );
        a.h.send_msg(clip(1, 100)).unwrap();
        b.h.send_msg(clip(2, 100)).unwrap();
        next(&b);
        next(&a);
        std::thread::sleep(Duration::from_millis(100));
        let before = (a.h.loop_iterations(), b.h.loop_iterations());
        std::thread::sleep(Duration::from_millis(400));
        assert!(a.h.loop_iterations() - before.0 <= 5);
        assert!(b.h.loop_iterations() - before.1 <= 5);
    }

    #[test]
    fn sisa_plaintext_dan_tls_tersangga_dilayani_sebelum_poll_pertama() {
        let p = nb_connection_pair(DuplexOpts::default()).unwrap();
        let mut raw = RawPeer::new(p.client);
        let mut conn = p.server;
        raw.send_msg(&result_msg(1));
        // pindahkan ke plaintext rustls SEBELUM mux ada (tak ada waker yang akan memicu)
        let moved = wait_until(T, || {
            conn.pump_for_test().unwrap();
            let mut probe = [0u8; 0];
            conn.tls.reader().read(&mut probe).is_ok()
        });
        assert!(moved);
        // pesan kedua tetap di penyangga duplex (belum dibaca TLS)
        raw.send_msg(&result_msg(2));
        let s = side(conn, MuxConfig::default());
        assert_eq!(next_msg(&s), result_msg(1));
        assert_eq!(next_msg(&s), result_msg(2));
    }

    #[test]
    fn konfigurasi_tidak_sah_ditolak_dan_nol_berarti_bawaan() {
        let spawn = |cfg: MuxConfig| {
            let p = nb_connection_pair(DuplexOpts::default()).unwrap();
            Mux::spawn(p.client, cfg).map(|_| ())
        };
        let bad = |cfg| spawn(cfg).unwrap_err().kind();
        assert_eq!(
            bad(MuxConfig {
                part_bytes: MAX_PART_BYTES + 1,
                ..MuxConfig::default()
            }),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            bad(MuxConfig {
                send_buffer_bytes: MAX_SEND_BUFFER_BYTES + 1,
                ..MuxConfig::default()
            }),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            bad(MuxConfig {
                keepalive_interval: Duration::from_secs(3),
                dead_after: Duration::from_secs(3),
                ..MuxConfig::default()
            }),
            io::ErrorKind::InvalidInput
        );
        let d = MuxConfig::default();
        assert_eq!(
            (d.part_bytes, d.keepalive_interval, d.dead_after),
            (16 * 1024, Duration::from_secs(2), Duration::from_secs(6))
        );
        assert_eq!(MuxConfig::for_route(RouteClass::Slow).part_bytes, 2 * 1024);
        // K-WS12-6: kelas lambat 8 KiB (~0.4 s pada 20 KiB/s), cepat tetap 64 KiB.
        assert_eq!(
            MuxConfig::for_route(RouteClass::Slow).send_buffer_bytes,
            8 * 1024
        );
        assert_eq!(d.send_buffer_bytes, MAX_SEND_BUFFER_BYTES);
        // semua nol: bawaan, mux bekerja
        let zero = MuxConfig {
            high_queue: 0,
            normal_queue: 0,
            part_bytes: 0,
            normal_queue_bytes: 0,
            inbound_capacity: 0,
            keepalive_interval: Duration::ZERO,
            dead_after: Duration::ZERO,
            close_grace: Duration::ZERO,
            send_buffer_bytes: 0,
            inbound_retry: Duration::ZERO,
        };
        let (a, b) = pair(DuplexOpts::default(), zero.clone(), zero);
        let m = clip(1, 50_000);
        a.h.send_msg(m.clone()).unwrap();
        assert_eq!(next_msg(&b), m);
    }

    #[test]
    fn banyak_thread_input_dan_pesan_serentak_urutan_per_pengirim() {
        let cfg = MuxConfig {
            high_queue: 4096,
            ..MuxConfig::default()
        };
        let (a, b) = pair(DuplexOpts::default(), cfg, MuxConfig::default());
        const THREADS: i32 = 4;
        const EACH: i32 = 200;
        let hs: Vec<_> = (0..THREADS)
            .map(|t| {
                let h = a.h.clone();
                std::thread::spawn(move || {
                    for i in 0..EACH {
                        // Scroll tidak pernah digabung; dx = pengirim, dy = urutan
                        h.send_input(lease_id(), Input::Scroll { dx: t, dy: i })
                            .unwrap();
                        h.send_msg(clip((t * 1000 + i) as u64, 20)).unwrap();
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        let (mut scrolls, mut clips) = (Vec::new(), Vec::new());
        let mut seqs = Vec::new();
        while scrolls.len() < (THREADS * EACH) as usize || clips.len() < (THREADS * EACH) as usize {
            match next(&b) {
                Inbound::Frame(Frame::Input {
                    seq,
                    event: Input::Scroll { dx, dy },
                    ..
                }) => {
                    seqs.push(seq);
                    scrolls.push((dx, dy));
                }
                Inbound::Msg(Message::ClipData { version, .. }) => clips.push(version),
                other => panic!("tak terduga: {other:?}"),
            }
        }
        assert!(seqs.windows(2).all(|w| w[0] < w[1]));
        for t in 0..THREADS {
            let s: Vec<i32> = scrolls
                .iter()
                .filter(|(dx, _)| *dx == t)
                .map(|(_, dy)| *dy)
                .collect();
            assert_eq!(s, (0..EACH).collect::<Vec<_>>(), "input pengirim {t}");
            let c: Vec<u64> = clips
                .iter()
                .copied()
                .filter(|v| (*v / 1000) as i32 == t)
                .collect();
            assert!(c.windows(2).all(|w| w[0] < w[1]) && c.len() == EACH as usize);
        }
    }

    // ------------------------------------------------------------ (b) berlaju

    /// Penghitung byte monoton (diterima penulisan, atau diteruskan relay).
    type ByteCounter = Arc<dyn Fn() -> u64 + Send + Sync>;

    /// Penerima mencatat waktu tiba tiap frame tinggi dan pesan besar terakit.
    struct Probe {
        delays: Vec<Duration>,
        arrivals: Vec<Instant>,
        sent: Vec<Instant>,
        bigs: usize,
        /// Selisih penghitung byte relay antara kirim dan tiba (hanya `probe_counted`).
        ahead: Vec<u64>,
        /// Antrean kernel terukur (`queued()`) saat tiap frame tinggi dikirim.
        queued_at_send: Vec<u64>,
    }

    fn is_high(i: &Inbound) -> bool {
        match i {
            Inbound::Frame(_) => true,
            Inbound::Msg(m) => m.priority() == Priority::High,
            Inbound::Closed(_) => false,
        }
    }

    /// Kirim `bigs` dari `a`; selama itu kirim frame tinggi tiap `every` dan ukur jeda
    /// tiba di penerima `b`. Berhenti setelah semua `bigs` tiba.
    ///
    /// Bila `counter` ada (byte yang diteruskan relay ke penerima),
    /// tiap frame tinggi mencatat nilainya saat dikirim dan saat tiba. Selisihnya =
    /// byte yang melewati relay selama frame itu menempuh pipa = byte di depannya
    /// (ditambah frame itu sendiri), tidak bergantung pada kecepatan relay.
    /// `queued(sent)` memakai sampel penghitung yang sama saat kirim.
    fn probe_counted(
        a: &Side,
        b: Side,
        bigs: Vec<Message>,
        every: Duration,
        limit: Duration,
        counter: Option<ByteCounter>,
        queued: &dyn Fn(u64) -> u64,
    ) -> Probe {
        let n_big = bigs.len();
        let done = Arc::new(AtomicBool::new(false));
        let done_rx = done.clone();
        let Side { h: _bh, rx } = b;
        let rx_counter = counter.clone();
        let collector = std::thread::spawn(move || {
            let read = || rx_counter.as_ref().map_or(0, |c| c());
            let mut arrivals = Vec::new();
            let mut at_arrival: Vec<u64> = Vec::new();
            let mut got_bigs = Vec::new();
            while got_bigs.len() < n_big {
                match rx.recv_timeout(Duration::from_secs(20)) {
                    Ok(Inbound::Msg(m @ Message::ClipData { .. })) => got_bigs.push(m),
                    Ok(i) if is_high(&i) => {
                        at_arrival.push(read());
                        arrivals.push(Instant::now());
                    }
                    Ok(Inbound::Closed(k)) => panic!("tertutup dini: {k:?}"),
                    Ok(_) => {}
                    Err(e) => panic!("penerima macet: {e:?}"),
                }
            }
            done_rx.store(true, Ordering::SeqCst);
            // kuras sisa frame tinggi yang sudah dikirim sebelum pesan terakhir tiba
            while let Ok(i) = rx.recv_timeout(Duration::from_millis(300)) {
                if is_high(&i) {
                    at_arrival.push(read());
                    arrivals.push(Instant::now());
                }
            }
            (arrivals, got_bigs, at_arrival)
        });
        let expect = bigs.clone();
        for m in bigs {
            a.h.send_msg(m).unwrap();
        }
        let mut sent = Vec::new();
        let mut at_send: Vec<u64> = Vec::new();
        let mut queued_at_send: Vec<u64> = Vec::new();
        let start = Instant::now();
        let mut i = 0u32;
        while !done.load(Ordering::SeqCst) {
            assert!(start.elapsed() < limit, "melewati batas {limit:?}");
            sent.push(Instant::now());
            let r = match i % 4 {
                0 => a.h.send_msg(Message::Ping { n: i }),
                1 => a.h.send_msg(Message::Pong { n: i }),
                2 => a.h.send_msg(Message::LeaseRequest {
                    purpose: LeasePurpose::Focus,
                }),
                _ => a.h.send_frame(Frame::Response {
                    id: lease_id(),
                    nonce: [i as u8; 16],
                }),
            };
            r.expect("frame tinggi diterima");
            // Dibaca SETELAH frame masuk antrean: batas atas tegas (mux tak dapat lagi
            // mengisi potongan baru di depannya; bila frame sudah tertulis, selisih mengecil).
            let count = counter.as_ref().map_or(0, |c| c());
            at_send.push(count);
            queued_at_send.push(queued(count));
            i += 1;
            // Jarak tak seragam (deterministik, rata-rata ~1.1 x every): jarak tetap dapat
            // terkunci fase dengan siklus potongan dan selalu mengambil sampel pada fase sama.
            const SKEW: [u32; 7] = [100, 137, 83, 121, 94, 149, 111];
            std::thread::sleep(every * SKEW[i as usize % 7] / 100);
        }
        let (arrivals, got_bigs, at_arrival) = collector.join().unwrap();
        assert_eq!(got_bigs, expect, "pesan besar rusak/hilang");
        assert_eq!(arrivals.len(), sent.len(), "ada frame tinggi yang hilang");
        let delays = sent
            .iter()
            .zip(&arrivals)
            .map(|(s, r)| r.saturating_duration_since(*s))
            .collect();
        Probe {
            delays,
            arrivals,
            sent,
            bigs: n_big,
            ahead: at_send
                .iter()
                .zip(&at_arrival)
                .map(|(s, r)| r.saturating_sub(*s))
                .collect(),
            queued_at_send,
        }
    }

    fn max_gap(p: &Probe) -> Duration {
        p.arrivals
            .windows(2)
            .map(|w| w[1].duration_since(w[0]))
            .max()
            .unwrap_or_default()
    }

    /// Batas jeda: byte di depan (penyangga bawah + satu frame) pada laju `rate`,
    /// ditambah jitter dan kelonggaran penjadwalan.
    fn budget(
        buffer: usize,
        frame: usize,
        rate: u64,
        jitter: Duration,
        slack: Duration,
    ) -> Duration {
        Duration::from_secs_f64((buffer + frame) as f64 / rate as f64) + jitter + slack
    }

    /// Anggaran BYTE deterministik: byte yang diterima penulisan antara kirim dan tiba
    /// frame tinggi <= penyangga pipa (`cap`, terisi lagi di belakang frame) + satu `Part`
    /// penuh yang sudah di buffer TLS di depannya (kepala 17 + dua record TLS 2 x 22) +
    /// konstanta <= 1 KiB (frame itu sendiri, keepalive arah balik) + `rate * sched_ms / 1000`
    /// (jeda penjadwalan antara tiba dan pembacaan penghitung: pipa terus terkuras `rate`
    /// byte/s dan mux mengisinya lagi; terukur 2-4 KiB pada 512 KiB/s di mesin berbeban).
    /// Rute cepat memakai 20 ms (margin runner CI, review-WS-12-ulang-1 R-1); rute lambat
    /// 10 ms, karena 20 ms di sana meloloskan mutan M2b (laporan-tugas-merge-G1 butir 3).
    /// Mux yang menaruh dua `Part` (atau satu frame inline besar) di depannya melampauinya.
    fn assert_byte_budget(
        label: &str,
        p: &Probe,
        cap: usize,
        part_bytes: usize,
        rate: u64,
        sched_ms: u64,
        min: usize,
    ) {
        let bound = (cap + part_bytes + 17 + 2 * 22 + 1024) as u64 + rate * sched_ms / 1000;
        let worst = p.ahead.iter().max().copied().unwrap_or(0);
        eprintln!(
            "[ws12/{label}-byte] frame tinggi={} byte-di-depan-terburuk={worst} batas={bound} \
             (cap={cap} part={part_bytes})",
            p.ahead.len()
        );
        assert!(
            p.ahead.len() >= min,
            "terlalu sedikit sampel: {} < {min}",
            p.ahead.len()
        );
        assert!(
            worst <= bound,
            "byte di depan frame tinggi {worst} > anggaran {bound}"
        );
    }

    #[test]
    fn frame_tinggi_tidak_kelaparan_dan_dalam_anggaran_di_tautan_berlaju() {
        const RATE: u64 = 512 * 1024;
        const CAP: usize = 8 * 1024;
        let jitter = Duration::from_millis(20);
        let opts = DuplexOpts {
            rate_bytes_per_sec: Some(RATE),
            capacity: CAP,
            jitter: Some((jitter, 7)),
            ..DuplexOpts::default()
        };
        let (a, b, h) = pair_h(opts, MuxConfig::default(), MuxConfig::default());
        // Dua ClipData 1 MiB (batas teks sah) = 2 MiB mengalir (~4 detik pada 512 KiB/s).
        let bigs = vec![clip(1, 1024 * 1024), clip(2, 1024 * 1024)];
        let p = probe_counted(
            &a,
            b,
            bigs,
            Duration::from_millis(40),
            Duration::from_secs(30),
            Some(Arc::new(move || h.bytes_written() as u64)),
            &|_| 0,
        );
        let frame = MAX_PART_BYTES + 17 + 2 * 22; // satu Part + kepala + overhead dua record
        let bound = budget(CAP, frame, RATE, jitter, Duration::from_millis(200));
        let worst = p.delays.iter().max().copied().unwrap();
        eprintln!(
            "[ws12/b-cepat] frame tinggi={} terburuk={worst:?} batas={bound:?} jeda-maks={:?} bigs={}",
            p.delays.len(),
            max_gap(&p),
            p.bigs
        );
        // Bukti utama: byte (deterministik); waktu di bawah hanya pemeriksaan kewajaran.
        assert_byte_budget("b-cepat", &p, CAP, MAX_PART_BYTES, RATE, 20, 50);
        assert!(
            worst <= bound,
            "jeda terburuk {worst:?} > anggaran {bound:?}"
        );
        // Tanpa prioritas jeda terburuk >= waktu seluruh pesan (~4 s); anggaran jauh di bawahnya.
        assert!(bound < Duration::from_millis(1000));
        let _ = p.sent;
    }

    #[test]
    fn rute_lambat_20kib_frame_tinggi_mengalir_selama_clipdata_besar() {
        const RATE: u64 = 20 * 1024;
        // Pipa lebih kecil dari satu potongan (2 KiB): byte yang ditahan buffer TLS mux
        // menjadi suku dominan pada selisih penghitung. Pada pipa >= 2 potongan, pipa
        // menyerap potongan kedua sekaligus dan anggaran 2 `Part` tak terbedakan dari 1
        // (lihat tes menengah di bawah yang memakai 4 KiB seperti `lease_lambat`).
        const CAP: usize = 1024;
        let jitter = Duration::from_millis(20);
        let opts = DuplexOpts {
            rate_bytes_per_sec: Some(RATE),
            capacity: CAP,
            jitter: Some((jitter, 11)),
            ..DuplexOpts::default()
        };
        let slow = MuxConfig::for_route(RouteClass::Slow);
        let (a, b, h) = pair_h(opts, slow.clone(), slow);
        // 96 KiB (bukan 1 MiB, yang butuh ~51 s pada 20 KiB/s): batas jeda tidak bergantung
        // pada panjang pesan, hanya pada penyangga + satu potongan. Frame tinggi tiap ~55 ms
        // (lebih rapat dari heartbeat 400 ms, dan lebih rapat dari satu potongan lambat ~103 ms
        // sehingga frame pertama tiap rentetan tertahan di fase terburuk): ~85 sampel melintas.
        let p = probe_counted(
            &a,
            b,
            vec![clip(1, 96 * 1024)],
            Duration::from_millis(50),
            Duration::from_secs(30),
            Some(Arc::new(move || h.bytes_written() as u64)),
            &|_| 0,
        );
        let frame = MAX_PART_BYTES_SLOW + 17 + 2 * 22;
        let bound = budget(CAP, frame, RATE, jitter, Duration::from_millis(250));
        let worst = p.delays.iter().max().copied().unwrap();
        let gap = max_gap(&p);
        eprintln!(
            "[ws12/b-lambat] frame tinggi={} terburuk={worst:?} batas={bound:?} jeda-maks={gap:?}",
            p.delays.len()
        );
        assert_byte_budget("b-lambat", &p, CAP, MAX_PART_BYTES_SLOW, RATE, 10, 40);
        assert!(
            worst <= bound,
            "jeda terburuk {worst:?} > anggaran {bound:?}"
        );
        // masa lease kelas lambat 1500 ms: tak ada celah antar-tiba yang melampauinya
        assert!(
            gap < Duration::from_millis(1500),
            "celah {gap:?} >= masa lease"
        );
    }

    /// Cacat 1: pesan normal 3-15 KiB muat inline, tetapi di rute lambat harus tetap
    /// dipotong 2 KiB; frame inline 15 KiB menaruh ~8 potongan lambat di depan frame tinggi.
    #[test]
    fn rute_lambat_clipdata_menengah_dipotong_dan_frame_tinggi_dalam_anggaran() {
        const RATE: u64 = 20 * 1024;
        const CAP: usize = 4 * 1024;
        let jitter = Duration::from_millis(20);
        let opts = DuplexOpts {
            rate_bytes_per_sec: Some(RATE),
            capacity: CAP,
            jitter: Some((jitter, 13)),
            ..DuplexOpts::default()
        };
        let slow = MuxConfig::for_route(RouteClass::Slow);
        let (a, b, h) = pair_h(opts, slow.clone(), slow);
        // 6 x 15 KiB + 3, 5, 8 KiB = ~106 KiB (~5.3 s pada 20 KiB/s); semuanya muat inline.
        let mut bigs: Vec<Message> = (0..6).map(|v| clip(v, 15 * 1024)).collect();
        bigs.extend([clip(10, 3 * 1024), clip(11, 5 * 1024), clip(12, 8 * 1024)]);
        let p = probe_counted(
            &a,
            b,
            bigs,
            Duration::from_millis(50),
            Duration::from_secs(40),
            Some(Arc::new(move || h.bytes_written() as u64)),
            &|_| 0,
        );
        let frame = MAX_PART_BYTES_SLOW + 17 + 2 * 22;
        let bound = budget(CAP, frame, RATE, jitter, Duration::from_millis(250));
        let worst = p.delays.iter().max().copied().unwrap();
        eprintln!(
            "[ws12/b-lambat-menengah] frame tinggi={} terburuk={worst:?} batas={bound:?} jeda-maks={:?}",
            p.delays.len(),
            max_gap(&p)
        );
        assert_byte_budget(
            "b-lambat-menengah",
            &p,
            CAP,
            MAX_PART_BYTES_SLOW,
            RATE,
            10,
            40,
        );
        assert!(
            worst <= bound,
            "jeda terburuk {worst:?} > anggaran {bound:?}"
        );
        assert!(max_gap(&p) < Duration::from_millis(1500));
    }

    #[test]
    fn putus_acak_dilaporkan_closed_tanpa_macet() {
        for seed in 0u64..6 {
            let kind = if seed % 2 == 0 {
                CutKind::Eof
            } else {
                CutKind::Reset
            };
            let opts = DuplexOpts {
                rate_bytes_per_sec: Some(4 * 1024 * 1024),
                capacity: 16 * 1024,
                jitter: Some((Duration::from_millis(5), seed + 1)),
                mtu: if seed % 3 == 0 { Some(700) } else { None },
                ..DuplexOpts::default()
            };
            let p = nb_connection_pair(opts).unwrap();
            let handle = p.handle.clone();
            let a = side(p.client, MuxConfig::default());
            let b = side(p.server, MuxConfig::default());
            let (ba, bb) = (a.h.binding(), b.h.binding());
            a.h.send_msg(clip(1, 1024 * 1024)).unwrap();
            b.h.send_msg(clip(2, 512 * 1024)).unwrap();
            let threshold = handle.bytes_written() + 20_000 + (seed as usize) * 37_000;
            assert!(
                wait_until(T, || handle.bytes_written() >= threshold),
                "seed {seed}"
            );
            handle.cut(kind);
            for (name, s) in [("a", &a), ("b", &b)] {
                let k = wait_closed(s);
                assert!(
                    matches!(
                        k,
                        io::ErrorKind::BrokenPipe
                            | io::ErrorKind::UnexpectedEof
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::InvalidData
                    ),
                    "seed {seed} sisi {name}: {k:?}"
                );
            }
            assert!(
                wait_until(T, || !ba.is_alive() && !bb.is_alive()),
                "seed {seed}"
            );
            assert_eq!(a.h.send_msg(ping(1)), Err(SendError::Closed));
        }
    }

    // ------------------------------------------------------------ (c) TCP nyata

    #[test]
    fn tcp_loopback_dua_arah_dan_tutup_bersih() {
        let link = tcp_nb_pair(None).unwrap();
        let a = side(link.client, MuxConfig::default());
        let b = side(link.server, MuxConfig::default());
        let (ba, bb) = (a.h.binding(), b.h.binding());
        let big_ab = clip(1, 800_000);
        let big_ba = clip(2, 300_000);
        a.h.send_msg(big_ab.clone()).unwrap();
        b.h.send_msg(big_ba.clone()).unwrap();
        a.h.send_frame(Frame::Grant { id: lease_id() }).unwrap();
        a.h.send_input(lease_id(), Input::Motion { dx: 1, dy: 2 })
            .unwrap();
        let mut seen = Vec::new();
        while seen.len() < 3 {
            seen.push(next(&b));
        }
        assert!(seen
            .iter()
            .any(|i| matches!(i, Inbound::Msg(m) if *m == big_ab)));
        assert!(seen
            .iter()
            .any(|i| matches!(i, Inbound::Frame(Frame::Grant { .. }))));
        assert!(seen
            .iter()
            .any(|i| matches!(i, Inbound::Frame(Frame::Input { .. }))));
        assert_eq!(next_msg(&a), big_ba);
        a.h.close();
        assert_eq!(wait_closed(&b), io::ErrorKind::ConnectionAborted);
        assert_eq!(wait_closed(&a), io::ErrorKind::NotConnected);
        assert!(wait_until(T, || !ba.is_alive() && !bb.is_alive()));
    }

    /// `Mux::spawn` benar-benar memasang `SO_SNDBUF` kelas rute (lambat 8 KiB),
    /// dibaca balik dari soket klien. Nilai aktual berbeda antar OS (Linux menggandakan
    /// lalu membulatkan ke atas; macOS membulatkan ke kelipatan/minimum sendiri), jadi
    /// yang diasersikan: lambat jauh di bawah bawaan OS dan di bawah rute cepat, serta
    /// dalam batas wajar di sekitar 8 KiB (<= 2x + 4 KiB selip pembulatan).
    #[test]
    fn spawn_installs_send_buffer_of_the_route_class_on_the_socket() {
        let measure = |cfg: MuxConfig| {
            let link = tcp_nb_pair(None).unwrap();
            let before = sndbuf_of(&link.client_sock);
            let _a = side(link.client, cfg);
            (before, sndbuf_of(&link.client_sock))
        };
        let (default, slow) = measure(MuxConfig::for_route(RouteClass::Slow));
        let (_, fast) = measure(MuxConfig::for_route(RouteClass::Fast));
        assert!(
            slow <= 2 * SLOW_SEND_BUFFER_BYTES + 4096,
            "lambat {slow} (bawaan OS {default})"
        );
        assert!(
            slow < default,
            "lambat {slow} tidak lebih kecil dari bawaan {default}"
        );
        assert!(
            slow < fast,
            "lambat {slow} tidak lebih kecil dari cepat {fast}"
        );
        assert!(fast <= MAX_SEND_BUFFER_BYTES + 4096, "cepat {fast}");
        // macOS membaca balik nilai persis; OS lain tetap memakai toleransi di atas.
        #[cfg(target_os = "macos")]
        assert_eq!(slow, SLOW_SEND_BUFFER_BYTES);
    }

    #[test]
    fn tcp_loopback_frame_tinggi_dalam_anggaran_saat_pesan_besar_mengalir() {
        const RATE: u64 = 1024 * 1024; // relay membatasi klien -> server
        let link = tcp_nb_pair(Some(RATE)).unwrap();
        let relayed = link.relayed.clone();
        let a = side(link.client, MuxConfig::default());
        let b = side(link.server, MuxConfig::default());
        // SO_SNDBUF sudah dipasang Mux::spawn; ukur nilai aktual (kernel boleh membulatkan).
        let sndbuf = sndbuf_of(&link.client_sock);
        assert!(
            sndbuf <= MAX_SEND_BUFFER_BYTES + 4096,
            "SO_SNDBUF aktual {sndbuf}"
        );
        // Both counters cover the same encrypted stream after the handshake.
        // Include both sockets and the bytes in transit between them. Reading
        // FIONREAD on the relay alone undercounts the outstanding writes.
        let queued = |forwarded| {
            a.h.shared()
                .written
                .load(Ordering::SeqCst)
                .saturating_sub(forwarded)
        };
        let bigs = vec![clip(1, 1024 * 1024), clip(2, 1024 * 1024)];
        let p = probe_counted(
            &a,
            b,
            bigs,
            Duration::from_millis(20),
            Duration::from_secs(30),
            Some(Arc::new(move || relayed.load(Ordering::SeqCst))),
            &queued,
        );
        // Anggaran DIUKUR DALAM BYTE, bukan waktu (K-WS12-4): relay berpacing menyusul
        // bergelombang, jadi waktu tiba tidak mencerminkan byte di depan frame.
        // Selisih penghitung relay antara kirim dan tiba = byte di depan frame + frame
        // itu sendiri. Kurangi byte yang diterima soket dan belum diteruskan
        // relay. Sisa mux dan rustls dibatasi satu Part, dua potongan relay
        // dan 8 KiB toleransi penjadwalan pengukuran. Tidak ada lagi tambahan
        // SO_SNDBUF karena pengukuran sudah mencakup antrean kirim.
        let part_frame = MAX_PART_BYTES + 17 + 2 * 22;
        let mux_bound = (part_frame + 2 * 2048 + 8 * 1024) as u64;
        let mux_ahead: Vec<u64> = p
            .ahead
            .iter()
            .zip(&p.queued_at_send)
            .map(|(a, q)| a.saturating_sub(*q))
            .collect();
        let worst_mux = mux_ahead.iter().max().copied().unwrap();
        let worst_ahead = p.ahead.iter().max().copied().unwrap();
        let worst_queued = p.queued_at_send.iter().max().copied().unwrap();
        let worst = p.delays.iter().max().copied().unwrap();
        eprintln!(
            "[ws12/c-tcp] frame tinggi={} sndbuf={sndbuf} antrean-kernel-maks={worst_queued} \
             byte-di-depan-terburuk={worst_ahead} sisa-mux-terburuk={worst_mux} \
             batas-mux={mux_bound} waktu-terburuk={worst:?} (kewajaran saja)",
            p.ahead.len()
        );
        assert!(
            p.ahead.len() >= 30,
            "terlalu sedikit sampel: {}",
            p.ahead.len()
        );
        assert!(
            worst_mux <= mux_bound,
            "byte di depan frame tinggi di luar antrean kernel {worst_mux} > anggaran {mux_bound}"
        );
        // kewajaran waktu longgar: jauh di bawah durasi seluruh pesan (~2 s pada 1 MiB/s)
        assert!(
            worst < Duration::from_millis(1000),
            "jeda terburuk {worst:?}"
        );
    }
}
