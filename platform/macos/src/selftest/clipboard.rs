//! Uji-diri clipboard. KERANGKA WS-01; diisi WS-21 TANPA mengubah `selftest/mod.rs` maupun biner
//! `tetituts-selftest` (titik masuk di bawah dipanggil `selftest::run`).
//!
//! Kontrak titik masuk: tambahkan aksi ke `report`. Berjalan di thread utama.

use super::Report;

/// Mode `clipboard`: baca/tulis lewat `clipboard::System`. Kerangka: satu aksi `fail`.
pub fn run_clipboard(report: &mut Report) {
    eprintln!("selftest clipboard: belum diimplementasikan");
    report.fail("clipboard", "belum diimplementasikan");
}
