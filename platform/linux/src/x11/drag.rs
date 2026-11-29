//! Seret-lepas berkas lintas perangkat (XDND). Kerangka WS-01: `Drag::new()` -> `Unsupported`
//! (port drag ditambah di batas G-4/G-5).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `x11::drag::Drag::new() -> io::Result<Drag>`
//! Pengisi: WS-71. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;

pub struct Drag {
    _private: (),
}

impl Drag {
    pub fn new() -> io::Result<Drag> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "drag: belum diimplementasikan (kerangka WS-01)",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_is_unsupported() {
        assert_eq!(
            Drag::new().err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
    }
}
