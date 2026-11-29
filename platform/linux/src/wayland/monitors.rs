//! Daftar monitor wayland. Kerangka WS-01: `monitors()` -> `Ok(vec![])` (kemampuan kosong K-8, seperti komponen nol), `watch` tidak melakukan apa pun.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `wayland::monitors::Provider::new() -> io::Result<Provider>`  (impl `MonitorProvider`)
//! Pengisi: WS-72. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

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
    fn monitors(&self) -> io::Result<Vec<MonitorInfo>> {
        Ok(Vec::new())
    }

    fn watch(&self, _changed: Sender<()>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_is_empty_list() {
        let p = Provider::new().unwrap();
        assert!(p.monitors().unwrap().is_empty());
        let (tx, _rx) = std::sync::mpsc::channel();
        p.watch(tx);
    }
}
