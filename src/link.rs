//! Tautan non-blocking dan mux (K-3, fitur `net`). Tipe ditulis WS-00 tanpa
//! implementasi; dibuktikan WS-04, diisi WS-12 (G-1).
//!
//! Aturan `Mux` (mengikat WS-12): satu `mio::Poll` dan **satu** `mio::Waker`
//! per mux (F-12). Antrean keluar `MuxHandle` dan `DuplexIo` non-soket
//! membangunkan loop lewat `Waker` yang sama. Mux adalah satu-satunya pemegang
//! kuat token umur sesi; `ControlBinding` dan koneksi data hanya memegang `Weak`.
#![allow(dead_code)]

use crate::control_session::{Frame, SessionId};
use crate::lease::Input;
use crate::ports::DuplexIo;
use crate::proto::{DeviceId, Message};
use std::io;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Weak};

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

/// Konfigurasi mux. Bidang lengkap ditentukan WS-12 (kapasitas antrean,
/// ukuran potongan menurut kelas rute, anggaran in-flight D-04).
#[derive(Clone, Debug, Default)]
pub struct MuxConfig {
    pub high_queue: usize,
    pub normal_queue: usize,
    pub part_bytes: usize,
}

pub struct Mux;

impl Mux {
    pub fn spawn(conn: NbConnection, cfg: MuxConfig) -> io::Result<(MuxHandle, Receiver<Inbound>)> {
        let _ = (conn, cfg);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "link::Mux belum tersedia (WS-12)",
        ))
    }
}

/// Pegangan kirim ke mux. Tidak pernah memblokir.
#[derive(Clone)]
pub struct MuxHandle {
    binding: ControlBinding,
}

impl MuxHandle {
    pub fn send_frame(&self, f: Frame) -> Result<(), SendError> {
        let _ = f;
        Err(SendError::Closed)
    }
    pub fn send_input(&self, lease: SessionId, input: Input) -> Result<(), SendError> {
        let _ = (lease, input);
        Err(SendError::Closed)
    }
    /// Kelas dari `Message::priority()`.
    pub fn send_msg(&self, m: Message) -> Result<(), SendError> {
        let _ = m;
        Err(SendError::Closed)
    }
    pub fn binding(&self) -> ControlBinding {
        self.binding.clone()
    }
    pub fn close(&self) {}
}
