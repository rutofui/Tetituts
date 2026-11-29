//! Daftar monitor macOS (`MonitorProvider`). KERANGKA WS-01; isi nyata dari WS-20.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `monitors::Provider::new() -> io::Result<Provider>` (impl `MonitorProvider`).
//! Pengisi: WS-21. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;
use std::sync::mpsc::Sender;
use tetituts::ports::MonitorProvider;
use tetituts::proto::MonitorInfo;

#[derive(Debug)]
pub struct Provider {
    _private: (),
}

impl Provider {
    pub fn new() -> io::Result<Provider> {
        Ok(Provider { _private: () })
    }
}

impl MonitorProvider for Provider {
    /// Kerangka: daftar kosong = kemampuan kosong (K-8), sama dengan komponen nol.
    fn monitors(&self) -> io::Result<Vec<MonitorInfo>> {
        Ok(Vec::new())
    }

    /// Kerangka: tidak melakukan apa pun (pengirim dibuang).
    fn watch(&self, _changed: Sender<()>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_reports_no_monitors_and_watch_is_noop() {
        let p = Provider::new().unwrap();
        assert!(p.monitors().unwrap().is_empty());
        let (tx, rx) = std::sync::mpsc::channel();
        p.watch(tx);
        assert!(rx.try_recv().is_err());
    }
}
