# Kontrak Tetituts (dibekukan di G-0b)

Kontrak K-1..K-6 dibuktikan WS-04 (gelombang 0b) dengan irisan tipis lalu
dibekukan (tag `kontrak-beku`, dibuat konduktor). Sumber kebenaran tetap kode:
dok di berkas Rust di bawah. Dokumen di direktori ini mencatat keputusan, bukti,
dan pemetaan yang tidak muat di komentar kode.

| Kontrak | Berkas kode | Catatan |
|---|---|---|
| K-1 tipe input dan frame lease | `src/lease.rs`, `src/control_session.rs` | Tidak berubah di G-0b. |
| K-2 pesan protokol | `src/proto.rs`, `src/pair_sas.rs` | `Message::validate`, `transfer_done_bounded`. |
| K-3 port adaptor dan tautan | `src/ports.rs`, `src/link.rs`, `src/transport.rs` | Pemetaan per OS di `kecocokan-port.md`. |
| K-4 API engine dan kait | `src/engine/api.rs`, `src/engine/mod.rs` | Bukti kait di `kait.md`. |
| K-5 IPC | `src/engine/api.rs`, `fixtures/ipc/**`, `tests/ipc_snapshot.rs` | Snapshot fixture. |
| K-6 tata letak v2 | `src/layout_doc.rs`, `fixtures/layout/**` | `layout_doc::hexid` ikut beku. |
| K-LAPORAN | `desktop/packaging/selftest.sh` (pembaca) | `laporan-uji-diri.md`. |

## Dokumen

- `perubahan-g0b.md`: semua perubahan dan keputusan kontrak di G-0b, plus status
  temuan yang diteruskan dari review WS-00 dan WS-03. Baca ini dulu.
  Bagian "Batas G2→G3" mencatat bidang IPC aditif untuk G3 dan makna
  `PeerView.addresses`.
- `kecocokan-port.md`: tiap metode K-3 dipetakan ke macOS, Windows, X11, dan
  Wayland; celah diputuskan (U-n) atau diterima (T-n).
- `ketidakpastian.md`: hal yang tidak bisa ditutup di atas kertas (KT-n), bukti
  bahwa K-3 memuat tiap hasilnya, dan WS yang menutupnya.
- `kait.md`: bukti `SharingHooks`/`HookCtx` (sub-tugas 3) dan catatan untuk
  WS-30/WS-31.
- `pola-mux.md`: purwarupa loop mux (satu `mio::Poll` + satu `Waker`) dan catatan
  untuk WS-12.
- `rustls-d07.md`: bukti API rustls 0.23.46 untuk D-07/D-08 (A-5).
- `laporan-uji-diri.md`: format laporan uji-diri (K-LAPORAN) dari WS-03.

## Bukti yang dapat dijalankan

`tests/contract_slice.rs` (modul `tes_mux`, `d07`, `kait`) dan tes
`transport::tests` untuk pengikatan kanal data:

```sh
cargo test --locked --test contract_slice -- --test-threads=1
cargo test --locked --lib transport:: -- --test-threads=1
```

Mengubah kontrak setelah beku: ikuti "Prosedur perubahan kontrak" di plan
(permintaan ke orkestrator, penjaga kontrak di batas gelombang, utamakan aditif).
