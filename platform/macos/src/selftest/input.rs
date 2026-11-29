//! Uji-diri input dan capture. KERANGKA WS-01; diisi WS-20 TANPA mengubah `selftest/mod.rs` maupun
//! biner `tetituts-selftest` (titik masuk di bawah dipanggil `selftest::run`).
//!
//! Kontrak titik masuk: tambahkan aksi ke `report` (pass/fail/skip; izin hilang lewat
//! `Report::missing_permission`). Berjalan di thread utama.

use super::Report;

/// Mode `input`: klik, ketik, gulir lewat `inject::Sink`. Kerangka: satu aksi `fail`.
pub fn run_input(report: &mut Report) {
    eprintln!("selftest input: belum diimplementasikan");
    report.fail("input", "belum diimplementasikan");
}

/// Mode `capture`: tap capture dan chord darurat lewat `capture::Source`. Kerangka: satu aksi `fail`.
pub fn run_capture(report: &mut Report) {
    eprintln!("selftest capture: belum diimplementasikan");
    report.fail("capture", "belum diimplementasikan");
}
