//! Monitor dan DPI per monitor (EnumDisplayMonitors, pola prototypes/windows).
//! KERANGKA WS-01: semua metode trait K-3 diimplementasikan; `monitors()` kerangka = daftar kosong (K-8).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `monitors::Provider::new() -> io::Result<Provider>` (impl `MonitorProvider`).
//! Pengisi: WS-70. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;
use std::sync::mpsc::Sender;
use tetituts::ports::MonitorProvider;
use tetituts::proto::MonitorInfo;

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

    fn watch(&self, _changed: Sender<()>) {}
}
