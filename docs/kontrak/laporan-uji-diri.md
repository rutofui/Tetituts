# Kontrak K-LAPORAN: format laporan uji-diri

- **Sumber:** WS-03, `rincian/WS-03-kontrak.md` (folder rincian di `.orchestrator/20261129-0700-tetituts-plan-final`). Bagian yang disalin: konvensi umum (baris 3), konstanta (baris 4), CLI `selftest.sh` (baris 42-47), dan K-LAPORAN (baris 49-57). Amandemen putaran 1 dan 2 (baris 59-67) tidak menyentuh format laporan maupun CLI `--report`, sehingga tidak disalin.
- **Status:** dibekukan bersama kontrak G-0b (tag `kontrak-beku`).
- **Wajib diikuti (penulis laporan uji-diri):** WS-01, WS-20, WS-21, WS-40.
- **Pembaca:** skrip packaging WS-03, yaitu `selftest.sh`.

## 1. Format JSON

```json
{"version": 1, "mode": "input", "actions": [
  {"name": "click", "status": "pass", "detail": "teks bebas"},
  {"name": "type", "status": "fail", "detail": "…"},
  {"name": "capture-tap", "status": "skip", "detail": "izin Input Monitoring tidak ada"}
]}
```

## 2. Aturan

Konvensi umum (baris 3, sebagian):

> pesan galat ke stderr, `--help` mencetak pemakaian dan keluar 0, argumen salah → keluar 2.

Konstanta (baris 4):

> - Pengenal bundel: `local.tetituts.desktop`; nama bundel `Tetituts.app`; executable di dalam bundel SELALU `Contents/MacOS/tetituts-desktop` (apa pun nama berkas sumbernya).

CLI dan kode keluar `selftest.sh` (baris 42-47):

> `selftest.sh [--expect-identity <nama> | --allow-adhoc] [--timeout <detik>] <mode> [VAR=nilai…]`
> - Bawaan `--expect-identity "Tetituts Local Dev"`, `--timeout 240`. `<mode>` `[a-z-]+` diteruskan apa adanya.
> - Prasyarat (gagal → keluar 2): bundel terpasang ada; CFBundleIdentifier = `local.tetituts.desktop`; `codesign --verify --deep --strict` lulus; Authority pertama = nama yang diharapkan (atau ad-hoc bila `--allow-adhoc`); bundel tidak sedang berjalan.
> - Laporan baru di direktori mktemp; jalankan `open -n -W [--env VAR=nilai]… <app> --args --self-test <mode> --report <berkas>`. Batas waktu: hentikan `open` dan proses executable bundel terpasang; keluar 3.
> - Parsing laporan (format K-LAPORAN di bawah). Kode keluar: 0 semua aksi `pass`; 1 ada `fail`; 2 prasyarat; 3 laporan tidak ada/tidak valid/aksi kosong/timeout; 4 tidak ada `fail` tetapi ada `skip` (tidak konklusif, BUKAN lulus). Cetak ringkasan per aksi.
> - Tidak pernah mengeksekusi biner bundel langsung dari terminal.

K-LAPORAN (baris 57):

> `status` ∈ `pass|fail|skip`; dengan `TETITUTS_REQUIRE_TCC=1` biner tidak boleh menulis `skip` untuk izin yang hilang (tulis `fail`). Bidang lain diabaikan pembaca. Laporan ditulis atomik (tulis ke `<berkas>.tmp` lalu rename).
