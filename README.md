# Tetituts

Tetituts dirancang agar satu mouse dan keyboard pada satu PC mengendalikan banyak PC (Windows, Linux, macOS) lewat LAN/Wi-Fi, IP atau hostname manual, Tailscale, dan Bluetooth, dengan clipboard teks dan file lintas PC. Saat ini baru jalur macOS yang dibangun dan diuji lokal di satu Mac; lihat Status di bawah sebelum memakainya. Rencana lengkap: [BUILDING_PLAN.md](BUILDING_PLAN.md).

## Status (jujur)

Proyek ini dibangun dan diuji lokal di satu Mac. **Belum ada dukungan OS, peran, fitur, atau rute yang diklaim.** Tidak ada gerbang fisik lintas perangkat yang lulus: semua sel kemampuan berstatus gerbang `menunggu-gerbang`. Status kode per sel (bukan dukungan): macOS `aplikasi-terkompilasi` (bundel ad-hoc dibangun; hanya `macos/both/file_transfer/lan` `terverifikasi-lokal`), Windows, Linux X11, Linux Wayland, dan rute Bluetooth `adaptor-terkompilasi` (cek silang lulus; aplikasi untuk target itu belum pernah dibangun, tidak ada kode Windows/Linux/BLE yang pernah dijalankan di perangkat nyata), drag native `belum dikerjakan` di semua OS. Windows, Linux, dan Bluetooth belum dapat dipakai.

- Matriks kemampuan per OS × peran × fitur × rute: [docs/matriks-kemampuan.md](docs/matriks-kemampuan.md) (dibangkitkan dari `desktop/support-matrix.json`: bidang `code_status` dan `gate_status`).
- Runbook gerbang fisik (GF-xx): [docs/gerbang/README.md](docs/gerbang/README.md).
- Bukti uji lokal per butir L: [docs/uji-lokal.md](docs/uji-lokal.md); butir yang butuh izin macOS atau manusia berstatus `terblokir-manusia`. Ringkasan status akhir: [BUILDING_PLAN.md](BUILDING_PLAN.md) bagian 10 dan `docs/laporan-akhir.md`.

## Struktur repo

| Jalur | Isi |
|---|---|
| `src/`, `tests/`, `fixtures/` | Paket inti `tetituts` (protokol, lease, sesi kendali, transfer, engine). Fitur `net` (bawaan) dan `dev-hooks` (kait uji, bawaan mati). |
| `desktop/` | Aplikasi desktop Tauri `tetituts-desktop` (`desktop/src`, UI di `desktop/ui`, uji UI di `desktop/ui-tests`, `desktop/support-matrix.json`, [desktop/TAILSCALE.md](desktop/TAILSCALE.md)). |
| `desktop/packaging/` | Skrip bundel macOS, identitas signing uji, peluncur profil, uji-diri. Lihat [desktop/packaging/README.md](desktop/packaging/README.md). |
| `platform/{macos,windows,linux,ble}/` | Adaptor per OS dan BLE; tiap paket mandiri (bukan workspace). `platform/macos` memuat biner `tetituts-selftest`. |
| `docs/kontrak/` | Kontrak antar-modul, termasuk [format laporan uji-diri](docs/kontrak/laporan-uji-diri.md). |
| `prototypes/` | Prototipe yang dipertahankan (macOS, Windows, Linux, editor tata letak). |

## Prasyarat

- Toolchain Rust (`cargo`).
- macOS untuk bundel, izin, dan uji-diri (skrip di `desktop/packaging/` memakai `codesign`, `security`, `open`).
- Node.js untuk uji UI (`node --test`).

## Membangun

Dari akar repo (opsi `--locked` mengikuti perintah verifikasi di plan):

```sh
# inti
cargo build --locked
# aplikasi desktop (tambahkan --features dev-hooks untuk build uji)
cargo build --locked --manifest-path desktop/Cargo.toml
cargo build --locked --manifest-path desktop/Cargo.toml --features dev-hooks
# biner uji-diri macOS (hanya ada dengan fitur dev-hooks)
cargo build --locked --manifest-path platform/macos/Cargo.toml --features dev-hooks --bin tetituts-selftest
```

Setiap paket punya direktori `target/` sendiri (`desktop/target`, `platform/macos/target`).

## Menjalankan dua profil di satu Mac

Aplikasi menerima `--profile <nama>` dan `--port <n>` (selalu ada, bukan kait uji; `desktop/src/profile.rs`). Nama profil 1..32 karakter `[A-Za-z0-9._-]`, bukan `.`/`..`/`default`, tidak diawali `-`, dan dinormalkan ke huruf kecil (`Uji` = `uji`). Tiap profil punya direktori dan akun keyring sendiri, sehingga dua instans dapat berjalan bersamaan.

Bundel dipasang lalu diluncurkan lewat LaunchServices (`desktop/packaging/install-dev.sh`, `run-profile.sh`):

```sh
desktop/packaging/install-dev.sh desktop/target/debug/tetituts-desktop --identity "Tetituts Local Dev" --replace
desktop/packaging/run-profile.sh a 24801
desktop/packaging/run-profile.sh b 24802
```

Port bebas (1..65535); `24801`/`24802` hanya contoh. Bundel terpasang di `~/Applications/Tetituts-dev/Tetituts.app` (atau `$TETITUTS_DEV_HOME`). `run-profile.sh <profil> <port> [VAR=nilai…]` meneruskan variabel lingkungan lewat `open --env`. Catatan: `run-profile.sh` belum menolak semua nama yang ditolak aplikasi (mis. `default`, lebih dari 32 karakter); aplikasi yang menolaknya, tanpa pesan terlihat.

## Izin macOS

Izin privasi (Accessibility, Input Monitoring, Jaringan Lokal, Bluetooth) melekat pada pengenal bundel `local.tetituts.desktop` dan identitas signing. Tanda tangan ad-hoc membuat izin hilang tiap build; pakai identitas "Tetituts Local Dev". Langkah manusia, rinci di [desktop/packaging/README.md](desktop/packaging/README.md):

1. **H-1a**: `desktop/packaging/create-dev-identity.sh` (di Terminal biasa; `--dry-run` untuk melihat dulu, `--check` untuk memeriksa).
2. **H-1b**: pasang bundel bertanda tangan dengan `install-dev.sh ... --identity "Tetituts Local Dev"`, lalu aktifkan Tetituts di Pengaturan Sistem → Privasi & Keamanan (Aksesibilitas, Pemantauan Input, Jaringan Lokal). Bundel berikutnya dengan identitas sama mewarisi izin.

**Jangan menjalankan biner di dalam bundel langsung dari terminal** (`.../Tetituts.app/Contents/MacOS/tetituts-desktop`): macOS akan mengatribusikan izin ke terminal. Luncurkan lewat `open`, `run-profile.sh`, atau `selftest.sh`.

## Uji-diri

Mode uji-diri `--self-test <mode> --report <berkas>` hanya ada pada build `dev-hooks` (K-9; biner desktop tanpa `dev-hooks` menolaknya dengan kode 2). Biner `tetituts-selftest` (`platform/macos/src/bin/selftest.rs`) mengenal `--self-test input|capture|clipboard`, serta subperintah `status` dan `request` untuk memeriksa dan meminta izin. Mode `ui` ada di biner desktop `dev-hooks` (lulus 26/0/0 pada bundel ad-hoc). Mode `input`, `capture`, dan `clipboard` sudah ada tetapi belum dijalankan dengan izin nyata: `terblokir-manusia (H-1a, H-1b)` (L-04, L-05, L-09 di `docs/uji-lokal.md`).

Setelah bundel `tetituts-selftest` terpasang (lihat H-1b di README packaging):

```sh
desktop/packaging/selftest.sh input TETITUTS_REQUIRE_TCC=1
```

`TETITUTS_REQUIRE_TCC=1` membuat izin yang hilang menjadi `fail`, bukan `skip`. Kode keluar `selftest.sh`: `0` semua aksi lulus, `1` ada aksi gagal, `2` prasyarat gagal (bundel/identitas), `3` laporan tidak ada/tidak valid/batas waktu, `4` ada aksi dilewati (tidak konklusif, bukan lulus). Format laporan: [docs/kontrak/laporan-uji-diri.md](docs/kontrak/laporan-uji-diri.md).

## Menjalankan tes

```sh
cargo test --all-targets --locked -- --test-threads=1                       # inti
cargo test --locked --manifest-path desktop/Cargo.toml -- --test-threads=1  # desktop
cargo test --locked --manifest-path platform/macos/Cargo.toml -- --test-threads=1
node --test --test-concurrency=1 "desktop/ui-tests/*.test.mjs"              # UI
bash desktop/packaging/tests/test-build.sh                                  # skrip packaging (juga test-identity.sh, test-launch.sh, test-identity-bundle.sh)
```

Daftar lengkap ("Perintah verifikasi menyeluruh") ada di bagian itu pada plan. Bila memakai orkestrasi multi-agent, perintah berat dijalankan lewat skrip pengaman sumber daya, satu per satu. Uji packaging yang meluncurkan bundel memakai sesi GUI.
