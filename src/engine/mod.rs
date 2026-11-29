//! Aktor engine (K-4). WS-00 hanya menyediakan registri dan `start` yang
//! mengembalikan galat "belum tersedia"; pemilik berikutnya: WS-30 (G-2), yang
//! mengisi `start` dan aktor di berkas ini. Tipe kontrak ada di [`api`] dan
//! dibekukan WS-00.
#![allow(dead_code)]

pub mod api;
pub mod control;
pub mod net;
pub mod sharing;

use crate::identity::Identity;
use crate::ports::Adapters;
use std::io;
use std::sync::mpsc;

pub use api::{EngineCommand, EngineConfig, EngineEvent, EngineHandle, Store};

/// Menjalankan engine (K-4). KERANGKA: selalu `ErrorKind::Unsupported`
/// ("engine belum tersedia (WS-30)"); tidak panik dan tidak memakai argumen.
pub fn start(
    cfg: EngineConfig,
    identity: Identity,
    adapters: Adapters,
    store: Box<dyn Store>,
) -> io::Result<(EngineHandle, mpsc::Receiver<EngineEvent>)> {
    let _ = (cfg, identity, adapters, store);
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "engine belum tersedia (WS-30)",
    ))
}
