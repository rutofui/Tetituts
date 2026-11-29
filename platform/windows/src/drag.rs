//! Seret-lepas lintas perangkat (OLE drag). Port drag ditambah di batas G-4/G-5.
//! KERANGKA WS-01: semua metode trait K-3 diimplementasikan; yang belum bisa → `Unsupported`.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `drag::Drag::new() -> io::Result<Drag>` (kerangka: Unsupported).
//! Pengisi: WS-70. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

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
