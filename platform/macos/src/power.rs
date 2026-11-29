//! Penjaga aktivitas macOS (`PowerHint`, IOPMAssertion). KERANGKA WS-01; isi dari WS-20.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `power::Guard::new(opts: &AdapterOpts) -> io::Result<Guard>` (impl `PowerHint`).
//! Pengisi: WS-21. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Kerangka: `hold_active` mengembalikan token kosong (tidak menahan apa pun).

use crate::AdapterOpts;
use std::io;
use tetituts::ports::PowerHint;

#[derive(Debug)]
pub struct Guard {
    profile: String,
}

impl Guard {
    pub fn new(opts: &AdapterOpts) -> io::Result<Guard> {
        Ok(Guard {
            profile: opts.profile.clone(),
        })
    }

    pub fn profile(&self) -> &str {
        &self.profile
    }
}

impl PowerHint for Guard {
    fn hold_active(&self, _reason: &str) -> Box<dyn Send> {
        Box::new(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_hold_active_is_inert() {
        let g = Guard::new(&AdapterOpts::new("p")).unwrap();
        assert_eq!(g.profile(), "p");
        let _held = g.hold_active("uji");
    }
}
