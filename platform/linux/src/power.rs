//! Penjaga aktivitas Linux (inhibitor logind `idle`/`sleep` lewat D-Bus). Kerangka WS-01.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `power::Guard::new(opts: &AdapterOpts) -> io::Result<Guard>`  (impl `PowerHint`)
//! Pengisi: WS-71. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Kerangka: `hold_active` mengembalikan token kosong (tidak menahan apa pun).

use crate::AdapterOpts;
use std::io;
use tetituts::ports::PowerHint;

pub struct Guard {
    profile: String,
}

impl Guard {
    pub fn new(opts: &AdapterOpts) -> io::Result<Guard> {
        Ok(Guard {
            profile: opts.profile.clone(),
        })
    }
}

impl PowerHint for Guard {
    fn hold_active(&self, _reason: &str) -> Box<dyn Send> {
        let _ = &self.profile;
        Box::new(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_guard_gives_token() {
        let g = Guard::new(&AdapterOpts::new("tes")).unwrap();
        drop(g.hold_active("kendali aktif"));
    }
}
