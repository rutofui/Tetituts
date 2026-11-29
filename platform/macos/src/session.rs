//! Peristiwa sesi macOS (kunci layar, tidur/bangun) (`SessionWatch`). KERANGKA WS-01; isi dari WS-20.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `session::Watch::new() -> io::Result<Watch>` (impl `SessionWatch`).
//! Pengisi: WS-21. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;
use std::sync::mpsc::Sender;
use tetituts::ports::{SessionEvent, SessionWatch};

#[derive(Debug)]
pub struct Watch {
    _private: (),
}

impl Watch {
    pub fn new() -> io::Result<Watch> {
        Ok(Watch { _private: () })
    }
}

impl SessionWatch for Watch {
    /// Kerangka: tidak melakukan apa pun (pengirim dibuang).
    fn watch(&self, _events: Sender<SessionEvent>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_watch_is_noop() {
        let w = Watch::new().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        w.watch(tx);
        assert!(rx.try_recv().is_err());
    }
}
