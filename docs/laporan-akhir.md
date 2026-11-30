# Laporan akhir Tetituts (WS-80, gelombang 6)

Tanggal: 2026-12-01. Dasar: HEAD `e45235f` (`orchestrator: gelombang 5`) ditambah perubahan WS-80 (47 berkas; di-commit konduktor sebagai 51ded94 dan digabung di 74f0394). Mesin: satu Mac Apple Silicon (macOS 27.3). Semua perintah berat dijalankan lewat `jalankan-aman.sh`; laporan ini ditulis dari log yang sudah ada dan tidak menjalankan perintah baru. Perbaikan 1 (review WS-80, bagian 10) menjalankan ulang tes yang terdampak; log di `RUN/rincian/WS-80-verifikasi/fix1/`. Berkas koordinasi (RUN): `/Users/ahmadluthfi/Documents/Tetituts/.orchestrator/20261129-0700-tetituts-plan-final`, disingkat `RUN`.

## 1. Ringkasan dan pernyataan DS-L

**DS-L belum tercapai (laporan lokal parsial).**

Butir L wajib yang belum `lulus` (10 dari 18):

| Butir | Status | Langkah manusia |
|---|---|---|
| L-03 | `terblokir-manusia (H-3)` | H-3 (bagian UI); bagian otomatis lulus |
| L-04 | `terblokir-manusia (H-1a, H-1b)` | H-1a, H-1b |
| L-05 | `terblokir-manusia (H-1a, H-1b, H-3)` | H-1a, H-1b, H-3 |
| L-06 | `terblokir-manusia (H-1a, H-1b, H-3)` | H-1a, H-1b, H-3 |
| L-08 | `terblokir-manusia (H-3, H-1b)` | H-1b, H-3 |
| L-09 | `terblokir-manusia (H-1b)` | H-1b |
| L-11 | `terblokir-manusia (H-3, H-1b)` | H-1b, H-3 |
| L-12 | `terblokir-manusia (H-1b)` | H-1b |
| L-15 | `terblokir-manusia (H-3, H-1b)` | H-1b, H-3 |
| L-18 | `terblokir-manusia (H-1a, H-1b, H-4)` | H-1a, H-1b, H-4 |

Delapan butir `lulus`: L-01, L-02, L-07, L-10, L-13, L-14, L-16, L-17. Tidak ada butir `gagal`. Semua butir di atas yang `terblokir-manusia` juga butuh H-3b setelah langkah H-nya dikerjakan, karena jalur macOS berubah sejak G-4 (bagian 3).

Pernyataan lain yang berlaku:

- Tidak ada gerbang fisik (GF-*) yang lulus. Tidak ada dukungan OS, peran, fitur, atau rute yang diklaim (bagian 4 dan 5).
- Q-10 dijawab (b): minimal satu arah drag native lintas OS wajib lulus GF-DRAG sebelum rilis ke orang lain. Drag native `belum dikerjakan` di semua OS (WS-75 berhenti), jadi **tidak ada rilis ke orang lain sekarang**. Zona drop hanya pengganti sementara, bukan pemenuhan permintaan "drag lintas layar".
- Windows, Linux (X11 dan Wayland), dan Bluetooth tidak diklaim. Statusnya `adaptor-terkompilasi` (cek silang) dan `menunggu-gerbang`; aplikasi desktop untuk OS itu belum pernah dibangun.
- Review adversarial akhir (`RUN/rincian/WS-80-review-akhir.md`): tidak ada temuan kritis atau tinggi. R-1, R-2 diperbaiki dan ditutup tes (`RUN/rincian/WS-80-S-F.md`); R-5 diperbaiki penuh (kasus peer baru dan peer lama) dan ditutup tes `engine::tests::failed_pairing_save_restores_manual_addresses` di Perbaikan 1; R-3 dicatat sebagai ERATA kontrak K-2 dan R-4 sebagai keterbatasan (bagian 7).

## 2. Status tiap workstream

Sumber: `RUN/laporan-WS-<nn>.md` (STATUS di baris awal) dan `RUN/review-WS-<nn>*.md`. Semua WS yang dijalankan lulus review adversarial setelah perbaikan; kolom "Catatan" memuat sisa yang bergantung pada manusia atau perangkat.

| WS | Status | Catatan | Rujukan |
|---|---|---|---|
| WS-00 | TUNTAS | Baseline dan kontrak inti | `laporan-WS-00.md` |
| WS-01 | TUNTAS | Kerangka paket platform | `laporan-WS-01.md` |
| WS-02 | TUNTAS | Kerangka desktop dan relokasi UI | `laporan-WS-02.md` |
| WS-03 | TUNTAS | Jalur ad-hoc dan identitas uji terbukti; jalur `--identity "Tetituts Local Dev"` terblokir-manusia (H-1a) | `laporan-WS-03.md` |
| WS-04 | TUNTAS | Irisan tipis; tag `kontrak-beku` | `laporan-WS-04.md` |
| WS-10 | TUNTAS | Transport multi-peer dan trust store | `laporan-WS-10.md` |
| WS-11 | TUNTAS | Pairing kode 6 digit | `laporan-WS-11.md` |
| WS-12 | TUNTAS | Lease tanpa I/O dan mux tautan | `laporan-WS-12.md` |
| WS-13 | TUNTAS | Router, tata letak, Broadcast | `laporan-WS-13.md` |
| WS-14 | TUNTAS | Sinkronisasi clipboard | `laporan-WS-14.md` |
| WS-15 | TUNTAS | Manajer transfer | `laporan-WS-15.md` |
| WS-16 | TUNTAS | Discovery, Tailscale, diagnostik rute | `laporan-WS-16.md` |
| WS-20 | TUNTAS (bagian murni) | Uji berizin menunggu H-1a, H-1b | `laporan-WS-20.md` |
| WS-21 | TUNTAS (bagian tanpa izin) | Uji-diri clipboard dari bundel terblokir-manusia (H-1a, H-1b) | `laporan-WS-21.md` |
| WS-30 | TUNTAS | Engine, sesi, jaringan, kendali, Broadcast | `laporan-WS-30.md` |
| WS-31 | TUNTAS (bagian kait) | Tiket hunk `src/engine/mod.rs` ditangani konduktor di G3 | `laporan-WS-31.md` |
| WS-40 | TUNTAS | Runtime desktop | `laporan-WS-40.md` |
| WS-50 | TUNTAS | UI perangkat, pairing, onboarding izin | `laporan-WS-50.md` |
| WS-51 | TUNTAS | UI tata letak multi-perangkat | `laporan-WS-51.md` |
| WS-52 | TUNTAS | UI transfer, zona drop, clipboard, Broadcast | `laporan-WS-52.md` |
| WS-53 | TUNTAS | UI koneksi manual, Tailscale, pengaturan | `laporan-WS-53.md` |
| WS-60 | TUNTAS | Verifikasi lokal; DS-L belum tercapai karena butir terblokir-manusia | `laporan-WS-60.md`, `docs/uji-lokal.md` |
| WS-70 | TUNTAS | Windows, `adaptor-terkompilasi`, `menunggu-gerbang` GF-WIN | `laporan-WS-70.md` |
| WS-71 | TUNTAS | Linux X11, `adaptor-terkompilasi` (uji Xvfb di Docker bukan bukti L), `menunggu-gerbang` GF-X11 | `laporan-WS-71.md` |
| WS-72 | TUNTAS | Linux Wayland, `adaptor-terkompilasi`, `menunggu-gerbang` GF-WL | `laporan-WS-72.md` |
| WS-74 | TUNTAS | Lapisan inti BLE dengan tautan tiruan; adaptor `adaptor-terkompilasi`; uji asap macOS terblokir-manusia (H-2) | `laporan-WS-74.md` |
| WS-75 | TUNTAS (bagian tanpa izin); spike BERHENTI | H-4 belum dilakukan, keputusan bawaan "berhenti"; L-18 `terblokir-manusia (H-4)` | `laporan-WS-75.md`, `docs/spike-drag-macos.md` |
| WS-76 | TIDAK DIJALANKAN | Bersyarat pada WS-75 "lanjut"; WS-75 berhenti | - |
| WS-77 | TUNTAS (bagian lokal) | Berkas CI dan bundler ditulis, belum pernah dijalankan (Q-2); `test-dist.sh` lulus; signing terblokir-manusia (H-DIST) | `laporan-WS-77.md` |
| WS-78 | TUNTAS | 11 runbook gerbang dan kerangka matriks | `laporan-WS-78.md` |
| WS-79 | TIDAK DIJALANKAN | Tertunda: menunggu perangkat dan Q-9; Q-9 diperlakukan (b) karena WS-75 berhenti | - |
| WS-80 | TUNTAS (belum di-commit) | Dokumen ini; kewajiban: `RUN/rincian/WS-80-kewajiban-status.md`; status sub-tugas: `RUN/status-WS-80.md` | `RUN/laporan-WS-80.md` (ditulis Opus) |

## 3. Status tiap butir L

Taksonomi plan: `lulus`, `gagal`, `terblokir-manusia (H-n)`, `ditunda (Q-n)`, `belum dikerjakan`. Q-3 tidak ditunda (G-5 dijalankan), jadi L-16 dinilai penuh.

### 3.1 Perbandingan build dengan WS-60 (H-3b)

HEAD sekarang `e45235f` + perubahan kerja; WS-60 menguji `5f8d14d` + perubahan kerja. `git diff --stat 5f8d14d -- platform/macos desktop/src src/engine` = 10 berkas, 1637 sisipan, 97 hapusan (`desktop/src/{cmd_net,cmd_state,runtime}.rs`, `platform/macos/src/{capture,permissions}.rs`, `platform/macos/tests/system_permissions.rs`, `src/engine/{control,mod,net,sharing}.rs`). **Jalur macOS berubah sejak G-4: ya.** Hash berbeda dari WS-60, jadi bukti manual WS-60 tidak berlaku untuk build ini (sumber: `RUN/rincian/WS-80-V2.md`).

| Artefak | sha256 build ini (WS-80, 2026-12-01) | Catatan WS-60 |
|---|---|---|
| Biner rilis `dist-release` (tanpa dev-hooks) | `6cfdd01c185a0932ef22b2aa834a9b1871e70215fe7833744930e3f1a575a2f7`; penanda hook di `strings` = 0 | tidak diukur WS-60 |
| Biner dev-hooks debug (`devhooks-debug`) | `a092a3bee2ebd55835c91ac5f9b5b1bab0a0c12b6c0433fa38e5e1ca25953986`; penanda = 3 | `c741772d…` (dibangun ulang kemudian menjadi `bbae86ee…`) |
| Executable dalam bundel ad-hoc | `e404f3b57fb90090f68fcc2eaf42fba49b94543ab95b30b0c8db4e21db4ad7d1` (`codesign -dv`: `Identifier=local.tetituts.desktop`, arm64, `flags=0x2(adhoc)`, tanpa TeamIdentifier) | `a203383d…` (selftest ui), `7d6d9b49…` (`--check` terakhir) |

Akibat: butir L manual yang jalur macOS-nya berubah tetap `terblokir-manusia`, dan H-3b ditambahkan ke syaratnya. Butir otomatis diukur ulang pada build ini (3.2). Tidak ada butir yang berstatus `lulus` di WS-60 turun status.

### 3.2 Tabel butir

| Butir | Status | Bukti (angka aktual) | Dibanding WS-60 / sisa |
|---|---|---|---|
| L-01 | `lulus` | Seluruh perintah bagian Regresi `rc=0` (`RUN/rincian/WS-80-verifikasi/ringkasan.md`): inti 987 passed / 0 failed / 2 ignored (setelah S-F; sebelum S-F 982; 989 setelah Perbaikan 1); `one_gib` 1 passed; platform macOS 172 (+2 ignored), windows 92, linux 85, ble 17 lulus; clippy bersih di semua paket; cek silang windows/linux (dengan dan tanpa `wayland`)/ble bersih; desktop 110 (tanpa) dan 129 (`dev-hooks`) lulus (111 dan 130 setelah Perbaikan 1); `node --test` 296 lulus / 0 gagal (297 setelah Perbaikan 1); uji Xvfb Linux di Docker 132 lulus / 0 gagal (`fix1/xvfb-linux.log`, bukan bukti L); prototipe linux/macOS/windows lulus; build desktop bawaan, `dev-hooks`, `dev-hooks,ble` selesai; 6 tes lama inti dihapus dengan pengganti setara tercatat di `RUN/rincian/WS-80-S-A-pemetaan-tes.md` | WS-60: inti 936, platform 170/25/41/3, desktop 108/125, node 289. Dua perintah "alat tambahan" (`cargo check` aplikasi inti dan desktop ke `x86_64-pc-windows-gnu`) gagal karena tidak ada `x86_64-w64-mingw32-gcc` (galat toolchain `cc-rs`/`ring`, bukan galat kode); plan menaruhnya di bagian "hanya bila alat tambahan tersedia", sehingga tidak menggagalkan L-01 tetapi membuat status aplikasi Windows tidak naik |
| L-02 | `lulus` | Tes integrasi dalam-proses (TLS loopback, adaptor palsu) `engine_pairing` 22, `engine_control` 15, `engine_broadcast` 7 dalam 987 lulus | Sama dengan WS-60 (`docs/uji-lokal.md` L-02); bukan bukti adaptor macOS nyata |
| L-03 | `terblokir-manusia (H-3)` (+H-3b) | Bagian otomatis lulus: `engine_pairing` 22 tes; `pair-restart.sh` `result=lulus` (pairing, `peers.json`, stop, trust bertahan, input diterima 359,6 ms setelah restart, identitas baru diblokir). `RUN/rincian/WS-80-verifikasi/v2-09-pair-restart.log` | WS-60: 327,5-368,8 ms; sebanding. Bagian UI (panel Sambung) butuh manusia |
| L-04 | `terblokir-manusia (H-1a, H-1b)` (+H-3b) | Tidak dijalankan: identitas "Tetituts Local Dev" belum dibuat; `--self-test input` dengan `TETITUTS_REQUIRE_TCC=1` butuh bundel bertanda tangan dan izin Accessibility | sama |
| L-05 | `terblokir-manusia (H-1a, H-1b, H-3)` (+H-3b) | Tidak dijalankan | sama; tuts media dan gesture trackpad tidak ditelan di Suppress (batas T-27, `docs/kontrak/kecocokan-port.md`) |
| L-06 | `terblokir-manusia (H-1a, H-1b, H-3)` (+H-3b) | Tidak dijalankan | sama |
| L-07 | `lulus` | `freeze.sh --report` `result=lulus`: A melepas tuts 468,3 ms, lease berakhir 468,4 ms; B beku, pengendali kembali lokal 894,2 ms (batas 2000 ms). `v2-06-freeze.log` | WS-60: 485,8-517,6 / 885,9-900,9 ms; sebanding. SIGSTOP, bukan cabut kabel (itu GF-PERF) |
| L-08 | `terblokir-manusia (H-3, H-1b)` (+H-3b) | `run-pair.sh --check` berhenti `rc=3` di gerbang H-1b sebelum meluncurkan bundel (bundel dibangun, tanpa kunci GUI atau proses sisa). `v2-05-run-pair-check.log` | sama (kode 3) |
| L-09 | `terblokir-manusia (H-1b)` (+H-3b) | Bagian lulus: clipboard teks dua arah dan B→C lewat hub (clipboard memori), adaptor `NSPasteboard` pasteboard bernama. Uji-diri pasteboard umum butuh bundel bertanda tangan | sama |
| L-10 | `lulus` | `big-transfer.sh` `result=lulus`, 24 baris lulus, termasuk `one_gib` (SHA-256 sumber = tujuan, loopback); log `v2-10-big-transfer.log`; juga `inti-onegib.log` | WS-60: `one_gib` 159 s, lulus. Laju ~8,4 MB/s (lihat keterbatasan K-16) |
| L-11 | `terblokir-manusia (H-3, H-1b)` (+H-3b) | Tidak dijalankan (`paste-files.sh --check-prereqs` memberi `rc=3`) | sama |
| L-12 | `terblokir-manusia (H-1b)` (+H-3b) | Bagian lulus lewat tes (alamat manual, galat yang membedakan, abaikan iklan sendiri tingkat unit). Dua instans mDNS nyata memicu dialog Jaringan Lokal macOS | sama; `TETITUTS_NO_DISCOVERY=1` dipakai skrip uji tanpa pengawasan (K-36/K-43) tetapi gerbang H-1b `run-pair` dipertahankan |
| L-13 | `lulus` | `tailscale-local.sh` `result=lulus`: tailscale ada, `BackendState` Running, IP `100.126.20.119`, `paired_a=1 paired_b=1`, `traffic_via_tailnet=tidak` (Mac yang sama). `v2-11-tailscale.log` | sama (IP sama). Hanya penguraian, pemilihan alamat, dan bind; lalu lintas tidak melewati tailnet |
| L-14 | `lulus` | Tanpa beban: 10000/10000 event, p50 0,3 / p95 0,7 / p99 1,1 / maks 3,5 ms (ambang p95 5 ms), seq hilang/ganda/gap 0 (`v2-07-latency.log`). Saat 1 GiB (`--under-load --events 60000`): 60000/60000, 24661 event dalam jendela transfer (tumpang tindih 24660 ms), p50 0,1 / p95 0,2 / p99 0,2 / maks 13,8 ms (ambang p95 10 ms), transfer 1073741824 B dalam 127,9 s, seq hilang/ganda/gap 0 (`v2-08c-latency-underload-60k.log`) | WS-60 debug: p95 0,6-0,7 dan 0,2 (maks 4,2). Maks tunggal 13,8 ms melebihi 10 ms, seperti catatan rilis WS-60 (12,4); ambang mengatur p95. Dua percobaan under-load dengan 10000 event bawaan lama gagal (pertama: transfer tidak selesai, `xfer_bytes=560287173`, `xfer_complete=0`, diduga disk penuh, dan jendela event tidak tumpang tindih; kedua: jendela event tidak tumpang tindih dengan transfer) dan BUKAN bukti; `latency.sh --under-load` kini bawaan 60000 event (lihat 7) |
| L-15 | `terblokir-manusia (H-3, H-1b)` (+H-3b) | Tidak dijalankan; prasyarat `run-pair.sh --check` terblokir H-1b | sama |
| L-16 | `lulus` | (a) cek silang bersih: `platform/windows` ke `x86_64-pc-windows-gnu`, `platform/linux` ke `x86_64-unknown-linux-gnu` dengan dan tanpa `--features wayland`, `platform/ble` ke windows-gnu dan linux-gnu; (b) `cargo check --no-default-features` host dan `--target x86_64-pc-windows-gnu` bersih; (c) tes logika murni di host lulus (windows 92, linux 85, ble 17); (d) TLS + kendali + kanal data di atas tautan BLE tiruan: `tests/ble_link.rs` 10 lulus; (e) `desktop/src/runtime.rs:309-315` memilih adaptor lewat `cfg(target_os)`. Log: `plat-*.log`, `inti-win.log`, `inti-nodefault.log`, `plat-ble-*.log` | Status tingkat aplikasi dicatat terpisah: aplikasi Windows dan Linux belum pernah dibangun. Cabang `cfg` Windows/Linux di desktop belum pernah dikompilasi (app-win-desk gagal lingkungan); butir (e) dinilai dari kode, bukan dari kompilasi |
| L-17 | `lulus` | 11 runbook `docs/gerbang/GF-*.md` ada; `docs/matriks-kemampuan.md` dan `desktop/support-matrix.json` sama persis (bagian 5); UI membaca JSON dan melabeli fitur macOS "belum terverifikasi", Windows/Linux/BLE "belum pernah dibangun untuk OS ini", drag native "belum tersedia" (`desktop/src/cmd_state.rs`, `desktop/ui/panels/connect.js`; tes desktop 111/130 dan `node --test` 297 lulus setelah Perbaikan 1) | Direkonsiliasi pada bukti akhir ini |
| L-18 | `terblokir-manusia (H-1a, H-1b, H-4)` | Keputusan spike tercatat: BERHENTI (`docs/spike-drag-macos.md`, `laporan-WS-75.md`); skrip H-4 `platform/macos/examples/drag_probe_h4.sh` belum dijalankan | Q-9 diperlakukan (b) |

## 4. Status tiap gerbang fisik (GF-*)

Semua gerbang membutuhkan perangkat nyata yang tidak ada pada putaran lokal ini. Runbook semuanya tersedia di `docs/gerbang/`. Plan tidak menetapkan langkah H-n untuk gerbang selain GF-DIST; karena itu gerbang tanpa bukti fisik berstatus `belum dikerjakan`. Bukti lokal tidak pernah menutup GF.

| Gerbang | Status | Alasan dan syarat |
|---|---|---|
| GF-MAC2 | `belum dikerjakan` | Butuh 2 Mac (+ perangkat ketiga untuk Broadcast ke subset); prasyarat H-1a, H-1b, H-3, H-3b |
| GF-WIN | `belum dikerjakan` | Butuh 1 PC Windows; aplikasi Windows belum pernah dibangun |
| GF-X11 | `belum dikerjakan` | Butuh 1 PC Linux sesi X11; bukti Xvfb Docker bukan bukti gerbang |
| GF-WL | `belum dikerjakan` | Butuh PC Linux dengan sesi GNOME dan KDE |
| GF-LAN | `belum dikerjakan` | Butuh 2 perangkat pada satu segmen (4 untuk GF-LAN.9) |
| GF-TS | `belum dikerjakan` | Butuh 2 perangkat pada tailnet; H-5 sudah (IP tailnet ada) tetapi L-13 tidak melewati tailnet |
| GF-BLE | `belum dikerjakan` | Butuh 2 perangkat berpenyesuai BLE; H-2 (izin Bluetooth) belum dilakukan |
| GF-DRAG | `belum dikerjakan` | Tidak ada kode drag native (WS-75 berhenti, WS-76 dan WS-79 tidak dijalankan). Q-10 (b): minimal satu arah lintas OS wajib lulus sebelum rilis ke orang lain |
| GF-PERF | `belum dikerjakan` | Butuh 2 perangkat, LAN kabel. Angka loopback L-14 dan L-07 bukan bukti gerbang |
| GF-KEY | `belum dikerjakan` | Butuh pasangan OS dengan layout berbeda |
| GF-DIST | `terblokir-manusia (H-DIST)` | Butuh kredensial signing dan mesin bersih; bukti lokal parsial hanya `desktop/packaging/tests/test-dist.sh` ALL PASS |

## 5. Matriks kemampuan

`docs/matriks-kemampuan.md` memuat Tabel A (96 sel: 4 OS x 8 (peran, fitur) x 3 rute) dan Tabel B (48 butir di luar grid), tiap baris dengan dua kolom: Status kode dan Status gerbang. `desktop/support-matrix.json` memuat 96 entri dengan bidang `code_status` dan `gate_status` (keputusan M-6). Semua baris `menunggu-gerbang`; tidak ada `lulus-gerbang`.

| Status kode | Tabel A (96 sel) | Tabel B (48 butir) |
|---|---|---|
| `terverifikasi-lokal` | 1 (`macos/both/file_transfer/lan`, L-10) | 0 (L-14/L-07 hanya loopback/SIGSTOP, bukan jalur baris; Perbaikan 1, C-1) |
| `aplikasi-terkompilasi` | 13 (macOS, bundel ad-hoc) | 19 (termasuk `X-PERF-P95-LAN`, `X-PERF-P95-1GIB`, `X-PERF-RELEASE-CABLE`) |
| `adaptor-terkompilasi` | 70 (7 macOS BLE, 21 Windows, 21 Linux X11, 21 Wayland) | 17 |
| `belum dikompilasi` | 0 | 3 (`X-DIST-WIN`, `X-DIST-LINUX`, `X-DIST-UPGRADE`) |
| `belum dikerjakan` | 12 (`drag_native`, 4 OS x 3 rute) | 9 (`X-DRAG-*`) |

**Pemeriksaan kecocokan (dilakukan saat menulis laporan ini, hanya membaca):** 96 baris Tabel A di markdown dicocokkan dengan 96 entri JSON (urutan, sel, `code_status`, `gate_status`): identik. Hitungan Status kode (1 / 13 / 70 / 12) sama di markdown, JSON, dan tabel keputusan `RUN/rincian/WS-80-S-E-matriks.md`. Hitungan Tabel B (0 / 19 / 17 / 3 / 9, setelah Perbaikan 1) sama dengan tabel keputusan yang sama. Laporan ini memakai angka yang sama. Satu-satunya sel `terverifikasi-lokal` diukur pada `5f8d14d` dan diulang WS-80 V2 (`big-transfer.sh` lulus); H-3b menguatkannya setelah komit akhir. UI (Perbaikan 1, C-2): `cmd_state::ipc_status` meneruskan `adaptor-terkompilasi`/`belum dikompilasi` apa adanya, sehingga sel Windows, Linux X11, Wayland, dan BLE macOS berlabel "Belum pernah dibangun untuk OS ini"; sel macOS lain "Belum terverifikasi pada perangkat nyata"; `drag_native` "Belum tersedia untuk OS ini". Bentuk IPC tidak berubah (`SupportCell.status` tetap string; `src/engine/api.rs` dan fixture IPC tidak disentuh). Label rute/OS tidak lagi ikut `drag_native` (sebelumnya sel `drag_native` `belum dikerjakan` membuat label LAN macOS menjadi "Belum tersedia untuk OS ini").

Selisih yang ditemukan di luar tiga berkas ini dicatat di bagian 7 (butir "Selisih dokumen lain").

## 6. Kewajiban WS-80

`RUN/rincian/WS-80-kewajiban-status.md` memetakan 45 entri kewajiban (K-01..K-45) ke bukti. Ringkasan: 42 selesai penuh, 1 selesai sebagian (K-44: tes Xvfb selesai; cek silang `desktop/src/runtime.rs` ke linux tidak dikerjakan, bisa lewat Docker dengan citra GTK/WebKit: `cargo check --manifest-path desktop/Cargo.toml --features wayland` di dalam wadah Linux), 2 keterbatasan (K-15, K-16). Penghapusan API lama (`run_authorized`, `run_controller`, `credentials_for`, `bind_data` lama, `LanAdvertisement::start` lama) selesai: grep akhir pada `src tests desktop/src platform/*/src` = 0 hasil, 6 tes lama dihapus dan dipetakan (`RUN/rincian/WS-80-S-A.md`, `-S-A-pemetaan-tes.md`). `Credentials::{connect,accept}` dipertahankan sebagai infrastruktur tes.

## 7. Keterbatasan

- **K-15**: crate `unicode-normalization` tidak ditambahkan (dependensi baru). Normalisasi NFC di `src/engine/sharing/xfer.rs` (`nfc`, baris 300) tetap komposisi minimal (huruf Latin + satu tanda U+0300..U+036F); tanpa Vietnam, Hangul, kana, urutan kanonik. Butuh keputusan menambah dependensi.
- **K-16**: laju transfer 1 GiB loopback ~8,4 MB/s (127,9 s) dengan jeda ~35 s sebelum byte pertama (P3); tidak diperbaiki. Tidak memblokir L-10 (hash cocok).
- **R-3 (ERATA K-2, Perbaikan 1 C-9)**: `ClipOffer` dari non-pengendali (origin asing atau `explicit:true`) ditolak per pesan (`ClipResult{applied:false}`, staging dibatalkan), bukan menutup koneksi seperti tertulis di K-2 (`src/clip_sync.rs:838-841`). `TransferOffer` dengan origin palsu juga hanya menghasilkan `Effect::CloseConnection` yang diterjemahkan menjadi Notice `transfer_protocol_violation` (`src/engine/sharing/xfer.rs:1324`), karena `HookCtx` (kontrak beku `src/engine/api.rs`) tidak punya penutup koneksi. Peer nakal tidak diputus. Erata tertulis di `docs/kontrak/perubahan-g0b.md` dan papan; menutup koneksi butuh perubahan kontrak `HookCtx`.
- **R-4**: log latensi di-flush per baris (`src/engine/control.rs:581`) di jalur input; hanya build `dev-hooks`, menggeser sedikit ukuran dan bisa menahan thread bila berkas log macet. Angka L-14 yang dilaporkan sudah memuat bias ini.
- **Aplikasi Windows**: `app-win-core` dan `app-win-desk` (cek silang aplikasi inti dan desktop ke `x86_64-pc-windows-gnu`) gagal karena tidak ada `x86_64-w64-mingw32-gcc`; status aplikasi Windows dan Linux tetap tidak naik ke `aplikasi-terkompilasi`. Jalan lokal: A-10 (`brew install mingw-w64`, lalu `langkah.sh app-win-core app-win-desk`) untuk Windows, dan Docker (Q-1 disetujui) dengan citra GTK/WebKit untuk cek aplikasi Linux; keduanya hanya menaikkan ke `aplikasi-terkompilasi` (biner dibangun), bukan bukti berjalan di OS itu.
- **`latency.sh --under-load`** kini bawaan 60000 event (sebelumnya 10000 yang tidak tumpang tindih dengan jendela transfer). Bukti L-14 memakai `--events 60000` eksplisit; tidak ada log terpisah untuk bawaan baru.
- **Ambang latensi** rute lambat dan Wi-Fi/Tailscale p95 belum ditetapkan pemilik produk. Angka tanpa vonis: loopback p95 0,7 ms (tanpa beban) dan 0,2 ms (saat 1 GiB); transfer ~8,4 MB/s; L-13 tidak melewati tailnet sehingga tidak ada p95 Tailscale. Vonis menunggu GF-PERF dan keputusan ambang.
- **L-13**: Tailscale di Mac yang sama; `traffic_via_tailnet=tidak`. Hanya penguraian, pemilihan alamat, dan bind yang dibuktikan.
- **Fallback Tailscale otomatis (perbaikan akhir 1, C-1)**: kini terpasang (probe saat start dan tiap 60 s dengan backoff; rute `Tailscale` per peer tepercaya; node diikat ke peer hanya setelah sesi TLS ter-pin berhasil). Hanya dibuktikan dengan tes otomatis berstatus tiruan dan alamat tailnet yang dialihkan ke loopback; belum pernah dijalankan di tailnet nyata (GF-TS.5b). Batas rancangan: port tujuan ditebak dari alamat IP lain peer (cadangan 24832); sebelum terikat, tiap probe hanya mencoba 4 node (nama cocok lebih dulu, sisanya bergilir), jadi di tailnet besar node yang benar bisa baru dicoba setelah beberapa menit; butuh CLI `tailscale`. Aturan D-14 "Cari di Tailscale hanya atas permintaan" diganti probe otomatis atas keputusan konduktor.
- **Pengerasan transfer berkas yang tersisa (C-7)**: cek ruang disk sebelum menerima hanya di Unix (`statvfs`); di Windows ENOSPC saat menulis tetap gagal bersih dengan `no_space`, tanpa penolakan awal. Xattr `com.apple.quarantine` (flag `0081`, agen `Tetituts`) dipasang pada berkas yang diterima di macOS; efek Gatekeeper belum diuji manual.
- **`pub mod testkit` dan `transport::Credentials` tanpa gerbang `cfg` (C-7)**: tidak dikerjakan. Menggerbanginya butuh fitur Cargo baru di `Cargo.toml` akar (kontrak beku) atau mengubah semua perintah verifikasi tes integrasi menjadi `--features dev-hooks`; tidak ada pemanggil produksi (grep), jadi risikonya hanya bila API itu dipakai lagi.
- **Disk penuh selama verifikasi V2** (100%, 185 MiB bebas di awal): satu link dev-hooks gagal karenanya (`No space left on device`) dan satu percobaan under-load tidak selesai (diduga karena disk penuh; log tanpa pesan ENOSPC); yang dihapus hanya cache build yang di-ignore di worktree ini (`desktop/target/release`, `desktop/target/debug/incremental`, `target/debug/incremental`). Sisa disk ~2,6 GiB; pembersihan worktree lain butuh konduktor atau pengguna.
- **Bundler Tauri dan CI belum dijalankan**: berkas CI (`.github/workflows/ci.yml`, termasuk job `ble` baru) ditulis tetapi tidak diaktifkan (Q-2: bawaan, tidak ada repo GitHub, orchestrator tidak pernah push). `X-DIST-WIN`, `X-DIST-LINUX`, `X-DIST-UPGRADE` = `belum dikompilasi`.
- **Drag**: hanya zona drop yang ada. Drag native `belum dikerjakan` di semua OS; WS-75 berhenti, WS-76 dan WS-79 tidak dijalankan.
- **Run-pair**: gerbang H-1b `run-pair.sh` dipertahankan karena iklan mDNS belum terbukti bebas dialog Jaringan Lokal; `TETITUTS_NO_DISCOVERY=1` hanya untuk bundel dev-hooks dan harus diteruskan lewat `open --env` atau biner langsung.
- **Hash**: bukti diukur pada `e45235f` + perubahan kerja belum di-commit; setelah penggabungan hash berubah. Jalur macOS berubah sejak G-4 (3.1), jadi H-3b wajib untuk butir manual.
- **Selisih dokumen lain**: `docs/uji-lokal.md` adalah catatan pengukuran WS-60; WS-80 menambahkan catatan rujukan ke laporan ini di kepala berkas dan memperbarui status tiket flush log latensi (K-17, selesai) dan laju 1 GiB (K-16, keterbatasan). Angka akhir ada di laporan ini.

## 8. Langkah manusia yang belum dilakukan

| ID | Yang harus dilakukan pengguna | Menutup / memblokir |
|---|---|---|
| H-1a | Jalankan `sh desktop/packaging/create-dev-identity.sh` (mulai dengan `--dry-run`, lalu tanpa opsi, lalu `--check`) untuk membuat identitas signing "Tetituts Local Dev" | Jalur `--identity` WS-03; syarat L-04, L-05, L-06, L-18 |
| H-1b | Pasang bundel bertanda tangan lewat `desktop/packaging/install-dev.sh`, lalu beri izin Accessibility, Input Monitoring, dan Jaringan Lokal ke `local.tetituts.desktop` (plus akses pasteboard bila macOS memintanya); setujui dialog Keychain pada peluncuran pertama | L-04, L-05, L-06, L-08, L-09 (pasteboard umum), L-11, L-12, L-15, L-18; uji berizin WS-20, WS-21, WS-75 |
| H-2 | Beri izin Bluetooth ke bundel | Uji asap BLE macOS; prasyarat GF-BLE |
| H-3 | Jalankan daftar periksa manual WS-60 (`docs/uji-lokal.md`, bagian "H-3"): pairing lewat panel Sambung, tahan huruf lalu lintasi tepi, ketik ke TextEdit di profil `b`, editor tata letak dengan monitor nyata, salin/tempel berkas ke Finder (`scripts/local/paste-files.sh`), tray/indikator/Ambil alih, kunci layar | L-03 (UI), L-05, L-06, L-08, L-11, L-15 |
| H-3b | Ulangi ringkas butir L manual pada build akhir setelah H-1a/H-1b/H-3, karena jalur macOS berubah sejak G-4 dan hash berbeda dari WS-60 | Keabsahan bukti semua butir manual di atas |
| H-4 | Jalankan `bash platform/macos/examples/drag_probe_h4.sh --replace` (10 percobaan per langkah); jalankan `sh scripts/local/berizin.sh` lagi sesudahnya untuk memulihkan bundel | L-18; keputusan lanjut/berhenti WS-75 (dan pembukaan WS-76) |
| H-DIST | Dengan akun Apple Developer, set `APPLE_SIGNING_IDENTITY` dan (`APPLE_API_KEY`, `APPLE_API_ISSUER`, `APPLE_API_KEY_PATH`), lalu `desktop/packaging/sign-notarize.sh <Tetituts.app>`; siapkan sertifikat Windows dan mesin bersih | GF-DIST |
| A-10 | `brew install mingw-w64`, lalu `bash RUN/rincian/WS-80-verifikasi/langkah.sh app-win-core` dan `... app-win-desk` | Cek silang aplikasi Windows (inti + desktop) secara lokal; dengan biner terbangun, sel Windows bisa naik ke `aplikasi-terkompilasi` (belum bukti berjalan) |
| Docker (Q-1, sudah disetujui) | Citra Linux dengan GTK/WebKit dev, lalu `cargo check --manifest-path desktop/Cargo.toml` (dan `--features wayland`) di dalam wadah | K-44 (cek silang `desktop/src/runtime.rs` ke linux); jalan lokal ke `aplikasi-terkompilasi` Linux tanpa GitHub |
| Q-2 (repo GitHub) | Buat repo GitHub privat dan aktifkan `.github/workflows/ci.yml` (`workflow_dispatch`) bila ingin build aplikasi di runner Windows dan Ubuntu | Naik ke `aplikasi-terkompilasi` untuk Windows dan Linux; mengubah `X-DIST-*` dari `belum dikompilasi` |

H-0 (A-1, Q-1, Q-9, Q-10) dan H-5 sudah selesai (jawaban di `RUN/tugas.md`, "Keputusan pengguna"; H-5: `tailscale ip -4` = `100.126.20.119`). Setelah semua langkah H ada, DS-L baru boleh dinyatakan tercapai bila semua butir di bagian 1 berstatus `lulus`; GF-* tetap hanya lewat perangkat nyata.

## 9. Bukti verifikasi

Log: `RUN/rincian/WS-80-verifikasi/` (nama berkas = nama langkah; `langkah.sh --daftar` mendaftar 33 langkah). Ringkasan: `ringkasan.md`. Re-run setelah S-F ada di `akhir/*.log`.

| Perintah (singkat) | Hasil | Log |
|---|---|---|
| `cargo test --all-targets --locked -- --test-threads=1` (inti) | 982 passed (V1); **987 passed**, 0 failed, 2 ignored setelah S-F | `inti-test.log`, `akhir/inti-test.log` |
| `cargo clippy --all-targets --locked -D warnings` (juga `--features dev-hooks`) | bersih | `inti-clippy.log`, `akhir/inti-clippy*.log` |
| `cargo check --locked --no-default-features` (host dan `x86_64-pc-windows-gnu`) | bersih | `inti-nodefault.log`, `inti-win.log` |
| `cargo test ... one_gib` | 1 passed | `inti-onegib.log` |
| platform macOS / windows / linux / ble: test | 172 (+2 ignored) / 92 / 85 / 17 passed | `plat-*-test.log` |
| platform: clippy dan cek silang (windows, linux, linux+wayland, ble ke windows dan linux) | semua `rc=0` | `plat-*-clippy.log`, `plat-win-x.log`, `plat-linux-x.log`, `plat-linux-wl.log`, `plat-ble-win.log`, `plat-ble-linux.log` |
| desktop test (tanpa dan dengan `dev-hooks`) | 110 dan 129 passed (juga setelah S-F) | `desk-test*.log`, `akhir/desk-test*.log` |
| desktop clippy, build, build `dev-hooks`, build/test/clippy `ble` | `rc=0` | `desk-*.log`, `akhir/desk-*.log` |
| `node --test --test-concurrency=1 desktop/ui-tests/*.test.mjs` | 296 pass, 0 fail; 297/0 setelah Perbaikan 1 | `ui-test.log`, `fix1/ui-test.log` |
| prototipe linux, macOS, windows (cek silang dan tes) | lulus | `proto-*.log` |
| cek silang aplikasi inti dan desktop ke `x86_64-pc-windows-gnu` | **gagal lingkungan** (`rc=101`, tidak ada `x86_64-w64-mingw32-gcc`) | `app-win-core.log`, `app-win-desk.log` |
| `cargo build --release --locked` desktop + `test-dist.sh dist-release` | build 51 s; `test-dist.sh` ALL PASS (kontrol "dev-hooks binary fails 7 checks" tidak di-SKIP) | `v2-01-build-release.log`, `v2-03-test-dist.log` |
| build `dev-hooks` debug | `rc=0` pada percobaan kedua (percobaan pertama gagal: disk penuh) | `v2-02-build-devhooks.log`, `v2-02b-build-devhooks.log` |
| `build-macos-app.sh devhooks-debug <dir>` (ad-hoc) | `rc=0`, `codesign -dv` ad-hoc | `v2-04-bundel.log` |
| `run-pair.sh --check` | `rc=3`, `terblokir-manusia (H-1b)` (sama dengan WS-60) | `v2-05-run-pair-check.log` |
| `freeze.sh --report` (L-07) | `result=lulus` | `v2-06-freeze.log` |
| `latency.sh --report` (L-14) | `result=lulus`, p95 0,7 ms | `v2-07-latency.log` |
| `latency.sh --under-load` (10000 event) | `rc=1` dua kali; bukan bukti | `v2-08*.log` |
| `latency.sh --under-load --events 60000` (L-14) | `result=lulus`, p95 0,2 ms | `v2-08c-latency-underload-60k.log` |
| `pair-restart.sh` (L-03 otomatis) | `result=lulus` | `v2-09-pair-restart.log` |
| `big-transfer.sh` (L-10) | `result=lulus` | `v2-10-big-transfer.log` |
| `tailscale-local.sh` (L-13) | `result=lulus`, `traffic_via_tailnet=tidak` | `v2-11-tailscale.log` |

Tidak ada langkah yang dihentikan dengan kode 75/96/97/98/99/143. Tidak ada rollout, migrasi, deploy, atau perubahan lingkungan di luar repo.

## 10. Perbaikan 1 (review adversarial WS-80, C-1..C-10)

Sumber: `RUN/review-WS-80.md`; rincian per cacat di `RUN/laporan-WS-80.md` ("Perbaikan 1"). Mutan dijalankan pada salinan pohon di scratchpad, bukan di worktree.

| Cacat | Perbaikan | Bukti |
|---|---|---|
| C-1 | Tiga baris Tabel B PERF turun dari `terverifikasi-lokal` ke `aplikasi-terkompilasi`; hitungan Tabel B 0 / 19 / 17 / 3 / 9 | `docs/matriks-kemampuan.md` Tabel B; bagian 5 |
| C-2 | `ipc_status` meneruskan `adaptor-terkompilasi`/`belum dikompilasi`; `supportFor` (UI) tidak lagi membiarkan `drag_native` menentukan label rute/OS | tes Rust `ipc_status_keeps_not_built_and_gate_wins` + asersi Windows di tes matriks; tes UI "matriks nyata"; mutan `ipc_status` lama dan mutan `supportFor` lama terbunuh |
| C-3 | Tes izin Bluetooth macOS mensyaratkan bukan `Unknown`/`NotApplicable` | mutan `bluetooth: PermState::Unknown` terbunuh (tes unit dan `tests/system_permissions.rs`) |
| C-4 | Bukti matriks: Xvfb 132 tes, bundel V2 `e404f3b5…`, angka V2 untuk PERF, `freeze.sh` sekali, `drag.rs:47` | `fix1/xvfb-linux.log`; diff Tabel A vs JSON kosong |
| C-5 | `engine_pairing` 22; "3x" dihapus; Q-9 (a) diperlakukan (b); penyebab under-load pertama "diduga disk penuh" | bagian 3, `BUILDING_PLAN.md` |
| C-6 | R-5 penuh: buku rute di-checkpoint sebelum `add_manual` dan dipulihkan bila simpan gagal (peer baru dan lama) | tes `failed_pairing_save_restores_manual_addresses`; kode sebelum perbaikan gagal tes (alamat `10.0.0.2` bocor) |
| C-7 | Jembatan capture dipisah ke `bridge()`; tes langsung bendera `stop` | mutan "selalu Fatal saat Disconnected" terbunuh |
| C-8 | A-10 dan Docker dicantumkan (bagian 7, 8); K-44 dikoreksi | bagian 6-8 |
| C-9 | ERATA K-2 (bukan perubahan kode; menutup koneksi butuh perubahan `HookCtx` beku) | `docs/kontrak/perubahan-g0b.md`, papan |
| C-10 | Tes `SO_SNDBUF` lambat = 8192 persis di macOS | mutan 12 KiB terbunuh |

Verifikasi ulang setelah Perbaikan 1 (log `fix1/`): inti test 989 lulus / 0 gagal; clippy inti dan desktop bersih; `cargo fmt --check` akar dan desktop bersih; `--no-default-features` host dan `x86_64-pc-windows-gnu` bersih; desktop 111 dan 130 (`dev-hooks`) lulus; UI 297 lulus; platform macOS 172 lulus + clippy bersih; Xvfb Linux 132 lulus.

Batas: build rilis, `test-dist.sh`, bundel ad-hoc, dan butir L otomatis (V2) dijalankan SEBELUM Perbaikan 1. Perubahan Perbaikan 1 menyentuh `src/engine/{mod,control,net}.rs`, `src/link.rs` (tes), `desktop/src/cmd_state.rs`, `desktop/ui/panels/connect.js`, dan tes; tidak menyentuh gerbang `dev-hooks`. Hash biner V2 (`e404f3b5…`, rilis `6cfdd01c…`) tidak lagi sama dengan pohon akhir; build ulang dan H-3b setelah komit akhir menutup selisih ini.

## 11. Perbaikan akhir 1 (review akhir, C-1..C-7)

Sumber: `RUN/review-akhir.md`; rincian per cacat dan bukti mutasi di `RUN/laporan-perbaikan-akhir-1.md`. Tiap tes regresi baru dibuktikan gagal tanpa perubahannya (mutasi pada berkas, salinan asli di scratchpad, lalu dipulihkan).

| Cacat | Perbaikan | Tes regresi |
|---|---|---|
| C-1 (D-14 Tailscale) | Probe otomatis saat start dan berkala; `Net::apply_tailscale` mengisi `RouteSource::Tailscale` per peer tepercaya; ikatan node hanya dari sesi TLS ter-pin; `paired_hint` diisi engine | `lan_fails_then_dial_succeeds_via_tailnet_and_binds_the_node`, `unbound_peers_skip_nodes_bound_to_other_peers_and_prefer_matching_names` (`src/engine/net.rs`), `tailscale_is_probed_at_start_and_periodically` (`tests/engine_pairing.rs`) |
| C-2 (memori penerima) | `end()` membuang manifest; `MAX_XFERS_PER_PEER` = 32 (gusur catatan berakhir tertua, `Busy` bila semua aktif) | `offer_cancel_berulang_catatan_dan_memori_terbatas` (1000x), `catatan_peer_penuh_aktif_semua_ditolak_busy` |
| C-3 (DoS `unknown_ca`) | Galat jabat tangan `connect_trusted` tidak lagi ditandai `unknown_ca`; hanya bacaan pertama setelah server terverifikasi | `plaintext_unknown_ca_before_server_auth_is_not_trusted` (server palsu) |
| C-4 (toggle tanpa efek) | `drag_native` selalu nonaktif; `ble` nonaktif bila desktop tanpa fitur `ble` (status sel `tidak-ada-di-build`, hanya memengaruhi label rute `ble`; lihat U-1 di bawah) | tes UI "C-4" dan "U-1", `ble_cells_follow_the_ble_build_feature` |
| C-5 (jendela tujuan tertutup) | `PairingResult.why = "target_window_closed"` bila tujuan menolak dengan `unknown_ca`; UI: "buka 'Izinkan pemasangan' di perangkat tujuan, lalu coba lagi" | `pairing_to_a_closed_window_reports_target_window_closed`, tes UI "pairing gagal diterjemahkan" |
| C-6 (relay B-1) | Tes relay 32 s memakai `ManualClock` di hub; `#[ignore]` dicabut (±2,4 s) | mutan B-1 (`!r.finished` dihapus) terbunuh |
| C-7 | README:3 jujur; pairing ulang tidak turun ke `pending`; nama berkas ber-bidi/pemisah baris ditolak; xattr karantina macOS; cek ruang disk + ENOSPC = `no_space`; penyimpanan pairing atomik bersama peran pengendali (D-08). Tidak dikerjakan: gerbang `cfg` testkit/`Credentials` (bagian 7) | `repairing_a_confirmed_peer_does_not_downgrade_it_to_pending`, `controller_role_save_failure_rolls_back_the_trust_entry`, `rejects_traversal_absolute_and_bad_components` (kasus bidi), `received_files_are_quarantined_on_macos`, `free_space_check_rejects_offers_larger_than_the_disk` |

Kontrak beku tidak diubah (`src/engine/api.rs`, fixture IPC, `tests/ipc_snapshot.rs`, proto/ports/lease/lib, `Cargo.toml` akar). Nilai string baru `PairingResult.why = "target_window_closed"` dan `SupportCell.status = "tidak-ada-di-build"` memakai bidang `String` yang sudah ada. `NetTuning` (bukan kontrak) mendapat `tailscale_auto` dan `tailscale_cli`; testkit mendapat `fail_next_settings_save`.

Verifikasi setelah perbaikan (lewat `jalankan-aman.sh`): inti 848 unit + 153 integrasi lulus, 0 gagal, 1 ignored (`one_gib`); perintah `--all-targets` tunggal berhenti di batas 300 s skrip pengaman (rc=98) saat `engine_sharing`, lalu target sisanya dijalankan terpisah dan lulus. clippy inti (dengan/tanpa `dev-hooks`) bersih; `cargo fmt --check` akar dan desktop bersih; `--no-default-features` host dan `x86_64-pc-windows-gnu` bersih; desktop 112 / 131 (`dev-hooks`) / 112 (`ble`) lulus; clippy desktop (tanpa fitur, `dev-hooks`, `ble`) bersih; build desktop dengan/tanpa `dev-hooks` bersih; UI 298 lulus. `platform/*` tidak disentuh. Batas yang sama dengan bagian 10: build rilis, bundel, dan butir L V2 tidak diulang; hash biner berubah lagi.

### Perbaikan akhir 2 (review akhir ulang 1, U-1/U-2 + opsional)

Rincian dan bukti mutasi ada di `RUN/laporan-perbaikan-akhir-1.md`, bagian "Putaran 2".

| Butir | Perbaikan | Tes regresi |
|---|---|---|
| U-1 (regresi C-4) | `supportFor` (`desktop/ui/panels/connect.js`) hanya menghitung sel `tidak-ada-di-build` bila yang ditanya rute `ble`. Label `controller`, `auto_accept_files`, `drag_native`, dan `wayland` tidak lagi menulis "Tidak disertakan di build ini". Status itu kini tercantum di `docs/matriks-kemampuan.md` | dua tes UI "U-1" (sel `macos/controller/capture` rute `lan` dan `ble`; matriks asli tanpa fitur `ble` untuk macOS, Windows, Linux) |
| U-2 (tes flaky) | CLI tiruan di `tailscale_is_probed_at_start_and_periodically` membaca `mode` sebelum mencatat hitungan | berkas `engine_pairing` 4x lulus; mutan urutan lama + jeda 0,3 s gagal deterministik |
| Opsional | `Meta.entries` relay dikosongkan saat cleanup dan diisi ulang bila tawaran ber-id sama datang lagi (`src/engine/sharing/xfer.rs`); tes batas per peer jalur `offer_relay`; `examples/headless_peer.rs` tanpa probe Tailscale otomatis | `relay_entries_dilepas_saat_cleanup_dan_diisi_ulang`, asersi di `forget_relay_membatalkan_kedua_kaki`, `relay_catatan_per_peer_terbatas` |

Verifikasi (lewat `jalankan-aman.sh`): UI 300 lulus; inti lib 850, `engine_pairing` 25 (4x), `engine_sharing` 32 + 1 ignored; clippy inti dengan/tanpa `dev-hooks` bersih; `cargo fmt --check` akar dan desktop bersih; desktop 112 / 131 (`dev-hooks`) / 112 (`ble`) lulus dan clippy ketiganya bersih; contoh `headless_peer` terbangun (dengan dan tanpa `dev-hooks`). Kontrak beku tidak diubah.
