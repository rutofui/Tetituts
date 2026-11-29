//! Pantau kunci/buka layar dan tidur/bangun (WTS, daya).
//! KERANGKA WS-01: semua metode trait K-3 diimplementasikan; yang belum bisa → `Unsupported`.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `session::Watch::new() -> io::Result<Watch>` (impl `SessionWatch`).
//! Pengisi: WS-70. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;
use std::sync::mpsc::Sender;
use tetituts::ports::{SessionEvent, SessionWatch};

pub struct Watch {
    _private: (),
}

impl Watch {
    pub fn new() -> io::Result<Watch> {
        Ok(Watch { _private: () })
    }
}

impl SessionWatch for Watch {
    /// Kerangka: tidak melakukan apa pun.
    fn watch(&self, _events: Sender<SessionEvent>) {}
}
