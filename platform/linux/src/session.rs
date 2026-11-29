//! Pengamat sesi Linux (logind lewat D-Bus: Lock/Unlock/PrepareForSleep). Kerangka WS-01.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `session::Watch::new() -> io::Result<Watch>`  (impl `SessionWatch`)
//! Pengisi: WS-71. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Kerangka: `watch()` tidak melakukan apa pun dan langsung kembali (pengirim dilepas).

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
    fn watch(&self, _events: Sender<SessionEvent>) {
        // Kerangka (WS-01): belum ada langganan logind. WS-71 mengisi.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_watch_returns_immediately_without_events() {
        let w = Watch::new().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        w.watch(tx);
        assert!(rx.try_recv().is_err());
    }
}
