//! Penjaga aktivitas (power request / SetThreadExecutionState).
//! KERANGKA WS-01: semua metode trait K-3 diimplementasikan; yang belum bisa → `Unsupported`.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `power::Guard::new(opts: &AdapterOpts) -> io::Result<Guard>` (impl `PowerHint`).
//! Pengisi: WS-70. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use crate::AdapterOpts;
use std::io;
use tetituts::ports::PowerHint;

pub struct Guard {
    _profile: String,
}

impl Guard {
    pub fn new(opts: &AdapterOpts) -> io::Result<Guard> {
        Ok(Guard {
            _profile: opts.profile.clone(),
        })
    }
}

impl PowerHint for Guard {
    /// Kerangka: penjaga kosong (tidak menahan sistem tetap aktif).
    fn hold_active(&self, _reason: &str) -> Box<dyn Send> {
        Box::new(())
    }
}
