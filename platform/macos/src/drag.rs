//! Drag lintas perangkat macOS. KERANGKA WS-01 (port drag ditambah di batas G-4/G-5).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `drag::Drag::new() -> io::Result<Drag>` (kerangka: `Unsupported`).
//! Pengisi: WS-20/WS-21 pada batas G-4/G-5. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;

#[derive(Debug)]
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
        assert_eq!(Drag::new().unwrap_err().kind(), io::ErrorKind::Unsupported);
    }
}
