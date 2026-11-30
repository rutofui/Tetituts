# Uji lokal (WS-60): status butir L-01..L-15 dan L-18

> Catatan WS-80 (G-6): angka di berkas ini adalah pengukuran WS-60. Angka ulang sesudah G-5 dan WS-80 (inti 987 lulus, desktop 110/129, node 296, L otomatis ulang, hash build baru) serta status akhir tiap butir L-01..L-18 ada di `docs/laporan-akhir.md`.

Dokumen ini mencatat apa yang dibuktikan, apa yang belum, dan apa yang menunggu manusia. Hanya butir berstatus `lulus` yang
punya bukti dari perintah di kolom bukti. Tes yang melewati dirinya sendiri tidak dihitung lulus. **DS-L BELUM tercapai**
(ada butir `terblokir-manusia`); dokumen ini adalah laporan lokal parsial, bukan klaim selesai.

## 1. Identitas pengukuran

| Item | Nilai |
|---|---|
| Tanggal | 2026-11-30 |
| Mesin | macOS 27.3 (build 26C5047e), `uname -m` = arm64, satu Mac (MacBook Pro), rustc 1.99.1 |
| Cabang / HEAD git | `t3/implement-ws60-task` / `5f8d14dce01f3cc08e7902cb98b4635b7c9e3b76` |
| Hash diff kerja | `git diff \| shasum -a 256` = `d5d1ce1262aaa878549335ba579dd581554e4ee7d6dd587fd11b3a0b897d02cb` (6 berkas, 545 sisipan, 61 hapusan; diukur 2026-11-30 21:40 WIB, sebelum berkas dokumen ini ditulis) |
| Berkas berubah (`git status --short`) | `M desktop/packaging/run-profile.sh`, `M desktop/packaging/tests/test-launch.sh`, `M examples/headless_peer.rs`, `M src/engine/net.rs`, `M src/transport.rs`, `M tests/engine_pairing.rs`, `?? scripts/` (di luar `git diff`; hash 16 hex pertama sha256 per berkas di bawah), kemudian ditambah `?? docs/uji-lokal.md` |
| Hash skrip (sha256 16 hex awal) | `_lat.py` 16852bb863b286ef; `berizin.sh` 68f05e7f49fe4593; `big-transfer.sh` f2a215b757489cae; `freeze.sh` 44b0f5ef94e522aa; `latency.sh` d566bbafba933e62; `lib.sh` 7c0f05643c416119; `pair-restart.sh` 54453387bb4eb6ee; `paste-files.sh` 14ec5a808cee8d46; `run-pair.sh` fde66d1f680fbd92; `tailscale-local.sh` bac10fceab45afbb |
| **Perbaikan 1** (2026-11-30, sesudah review) | `git diff \| shasum -a 256` = `3d567dbb703b87cdfaffa78deb90c0a44450882590b5105bdf649e9c3cf3ee1a` (6 berkas, 606 sisipan, 63 hapusan; `src/engine/net.rs` dan `src/transport.rs` berubah: N-1, N-2). Skrip: `berizin.sh` 4d350d6a7868943c; `big-transfer.sh` a9ed5a41e4ce5294; `freeze.sh` 55afc123b2730393; `latency.sh` 08b5e8934485c652; `lib.sh` 9462bb6d7f46a77e; `pair-restart.sh` 5a978fe80cd6eeac; `paste-files.sh` 8f9f40e55b53418e; `run-pair.sh` ff9a3f0b19c4fecf; `tailscale-local.sh` 86a4eebdd6d3df09 (`_lat.py` tetap). `headless_peer` debug dibangun ulang: sha256 `ebd0521af0a1d2a8c7ab0e4822e03d0c217dbdfde15735b5bab2607d8688e53d`. Angka L-07/L-14/L-13 di bawah diukur sebelum Perbaikan 1, kecuali yang ditandai "Perbaikan 1" di akhir dokumen |
| **Perbaikan 2** (2026-11-30, review ulang 1: E-1..E-3, N-a..N-d) | `git diff \| shasum -a 256` = `d46040d4bd39d9a4d9dc5283aeb58231eb3c7a01e0a893a380fa78fb21fb20b5` (6 berkas, 623 sisipan, 63 hapusan; hanya `src/engine/net.rs` berubah: satu tes baru). Skrip berubah: `run-pair.sh` b8d708c4ee17e178; baru `test-run-pair-ours.sh` 09f3b9453027ca6f; skrip lain sama dengan Perbaikan 1 |
| Biner desktop dev-hooks | sha256 `c741772dea4214689e30c3c647d24dad14add441e551f6ddc5536fbf9ecf33bd` (`desktop/target/debug/tetituts-desktop`, dicatat saat build bundel; sumber: `rincian/WS-60-bundel.md`). **Catatan:** biner di jalur itu kemudian dibangun ulang oleh L-01 (perintah 22 lalu 23, profil debug dengan/tanpa dev-hooks) dan kini ber-sha256 `bbae86eebeacc50639808de28c689bbd1dd244e2f8baef73763170c368c4e9c9`; angka bundel di bawah tidak terpengaruh |
| Executable dalam bundel (sesudah codesign ad-hoc) | selftest ui (26/0/0) dijalankan pada exe sha256 `a203383d34e870f70a8b5e507a0917cc923525b94cdbbfdf9fcf5f59607e0edf`. **Bundel di `target/local-dev` tidak tetap:** setiap `run-pair.sh --check` (tanpa `--skip-build`) membangun dan memasang ulang bundel, jadi sha exe berubah (Perbaikan 1: `eac9d90d…`; Perbaikan 2, `--check` terakhir: `7d6d9b494cb8a9fb9bf9b1adb64b75ebc6e7a01614c4e682b0f3561643633701`). Sha bundel yang berlaku = baris `exe_sha256=` keluaran `--check` terakhir; angka selftest ui hanya berlaku untuk `a203383d…` dan harus diulang bila bundel yang diuji perlu dipertahankan |
| Biner headless_peer (debug, dev-hooks) | `target/debug/examples/headless_peer` sha256 `6efdffd3ed5100d073d5221e640f3fc68e495dd3f4cb66c2567b939071a58f07`; tak ada sumber (`src`, `examples`) yang lebih baru dari biner ini |
| Profil build tiap pengukuran | L-01: `cargo test` profil dev (debug) dan tes desktop dengan/tanpa `dev-hooks`; L-07: debug; L-14: debug dan release (masing-masing 3 jalan); L-10 1 GiB: debug (tes `one_gib`); pair-restart: debug; selftest ui: bundel debug ad-hoc |

**Keadaan ini adalah worktree WS-60 sebelum digabung konduktor.** Semua hash di atas milik worktree
`/Users/ahmadluthfi/.t3/worktrees/Tetituts/t3-25ad5ffd-d0648cd524ae247f`, belum di-commit. Setelah penggabungan, hash
berbeda dan bukti harus diulang bila jalur kode berubah (H-3b).

Sumber angka: `RUN/rincian/WS-60-*.md` dengan `RUN` = `/Users/ahmadluthfi/Documents/Tetituts/.orchestrator/20261129-0700-tetituts-plan-final`
(`WS-60-L01.md`, `-skrip.md`, `-harness.md`, `-bundel.md`, `-k30p10.md`, `-peta-tes.md`, `-kewajiban.md`, `-dok.md`).
Semua perintah berat dijalankan lewat `~/.claude/skills/orchestrator/jalankan-aman.sh`; tidak ada kode keluar 75/96/97/98/99/143.

## 2. Status per butir

Taksonomi: `lulus`, `gagal`, `terblokir-manusia (H-n)`, `ditunda (Q-n)`, `belum dikerjakan`. Tidak ada butir `gagal`.
Rincian per sub-butir ke tes ada di `rincian/WS-60-peta-tes.md` (hasil pembacaan kode; nomor baris dapat bergeser).

| ID | Status | Bukti (perintah + angka aktual) | Sisa / sebab |
|---|---|---|---|
| L-01 | **lulus** | `cargo test --all-targets --locked -- --test-threads=1` = 936 lulus / 0 gagal / 2 ignored (798, 32, 7, 15, 21, 31, 14, 4, 14, 0 per biner); clippy `-D warnings` bersih; `cargo check --no-default-features` (host dan `x86_64-pc-windows-gnu`) OK; `--ignored one_gib` 1/0/0; platform/macos 170/0/2, windows 25, linux 41, ble 3; desktop 108 (tanpa dev-hooks) + 125 (dev-hooks) lulus; `node --test --test-concurrency=1 desktop/ui-tests/*.test.mjs` = 289 lulus / 0 gagal / 0 skip, 12 berkas (broadcast, connect, devices, geometry, indicator, layout, onboarding, pointer, selftest, settings, shell, transfer); `headless_peer` 5/0/0; `test-launch.sh` 73/73; `test-build.sh` ALL PASSED (63 PASS, 0 FAIL). Sumber: `rincian/WS-60-L01.md` (31 perintah, semua kode keluar 0) | 2 tes inti ignored dan 2 tes platform/macos ignored tidak dihitung lulus (`relay_with_conflict_answered_after_32s_still_completes` dinilai terpisah, lihat L-10). `test-identity*.sh` tidak dijalankan (menyentuh keychain). Pemetaan tes lama -> baru: bagian 4 (53/53 inti, 9/9 desktop, 6/6 JS; tidak ada yang tak terpetakan; pengganti sebagian/dihapus beralasan tercatat). **Cakupan ulang sesudah perubahan kode:** 31 perintah di atas diukur sebelum Perbaikan 1; `src/engine/net.rs` dan `src/transport.rs` berubah sesudahnya, jadi target yang relevan diulang dan lulus: reviewer ulang 1 (sumber identik Perbaikan 1) `engine_pairing` 21/0, `engine_control` 15/0, `engine_sharing` 31/0 (2 ignored), `loopback_control` 4/0, `--lib transport engine::net` 94/0, clippy `--all-targets --features dev-hooks -D warnings` bersih; Perbaikan 2 `engine_pairing` 21/0, `--lib engine::net transport` 95/0, clippy dengan/tanpa `dev-hooks` bersih, `fmt --check` bersih. WS-80 cukup mengulang suite penuh sekali sesudah penggabungan |
| L-02 | **lulus** | Tes integrasi dalam-proses (TLS loopback rustls nyata, adaptor palsu): `fleet_pairs_one_controller_with_three_targets_...` (engine_pairing), `focus_moves_a_b_c_and_routes_input_well_inside_the_lease_lifetime`, `target_silence_returns_controller_local_within_two_seconds` (engine_control), `input_reaches_all_members_and_no_non_member`, `a_member_that_stops_replying_is_dropped_without_stalling_the_others`, `a_member_whose_lease_expires_is_dropped_and_the_rest_continue` (engine_broadcast); semuanya di dalam 936 lulus L-01. Sumber: `rincian/WS-60-peta-tes.md` bagian L-02 | "Lambat" dan "putus" disimulasikan (`freeze` proxy, lease kedaluwarsa), bukan soket diputus; pembekuan proses nyata dibuktikan L-07 |
| L-03 | **terblokir-manusia (H-3)** | Bagian otomatis lulus: sukses/ditolak/kedaluwarsa/3 percobaan/MITM dalam `tests/engine_pairing.rs` (21 lulus). **K30-P10 diperbaiki**: dialog lawan kini tertutup < 1 s setelah penolakan/putus (dulu 120 s); `lib engine::net` 29 lulus, `transport` 63 lulus, tes baru 8/8 x3 (`rincian/WS-60-k30p10.md`). Perbaikan 1 (N-1): lawan yang sudah Confirm lalu putus juga menutup dialog segera (`engine::net::tests::peer_loss_after_early_confirm_closes_the_dialog_at_once`); kini `transport`+`engine::net` 94 lulus, `engine_pairing` 21 lulus (`rincian/WS-60-n1n2.md`). **Peer bertahan setelah restart**: `scripts/local/pair-restart.sh` 3x lulus (bagian 3.1) | Bagian UI (pairing lewat klik, kode 6 digit tampil di dua jendela) butuh manusia (H-3) dan bundel dengan jendela. Cabut kepercayaan memutus koneksi: ditutup tes `forgotten_peer_is_refused_on_reconnect` dan tes sharing (parsial menurut peta-tes) |
| L-04 | **terblokir-manusia (H-1a, H-1b)** | Tidak dijalankan: identitas "Tetituts Local Dev" belum ada (`security find-identity -v -p codesigning` = 0 valid identities). `berizin.sh` jalur (a) dicoba: keluar 3 dengan langkah H-1a | `--self-test input` dengan `TETITUTS_REQUIRE_TCC=1` butuh bundel bertanda tangan + izin Accessibility. Jalankan `sh scripts/local/berizin.sh` setelah H-1a dan H-1b |
| L-05 | **terblokir-manusia (H-1a, H-1b, H-3)** | Tidak dijalankan. Bagian otomatis (`selftest capture`) lewat `berizin.sh` | Capture tahan, chord darurat, watchdog 20 s, dan "menahan huruf lalu melintasi tepi" butuh Input Monitoring dan manusia menekan tuts. Batas yang dicatat: tuts media dan gesture trackpad tidak ditelan (T-27) |
| L-06 | **terblokir-manusia (H-1a, H-1b, H-3)** | Tidak dijalankan | Rantai keyboard capture (a) -> TLS -> injeksi (b) -> TextEdit butuh izin dan manusia |
| L-07 | **lulus** | `scripts/local/freeze.sh` 3x lulus (batas 2000 ms), debug. Lihat tabel 3.2 | Hanya peer tanpa GUI + sumber berskrip; cabut kabel nyata tetap GF-PERF |
| L-08 | **terblokir-manusia (H-3, H-1b)** | `run-pair.sh --check --skip-build` -> kode 3 `terblokir-manusia (H-1b)`: peluncuran bundel memicu mDNS dan dialog Jaringan Lokal (`rincian/WS-60-bundel.md`). UI tata letak teruji tingkat JS (`layout.test.mjs`, dalam 289) | Editor dengan monitor nyata + perangkat profil `b`, drag, Terapkan/Batal, pulih setelah restart butuh bundel berjalan dan manusia |
| L-09 | **terblokir-manusia (H-1b)** | Bagian lulus: tes integrasi clipboard teks dua arah dan B -> C lewat hub (clipboard memori, dalam 936 lulus); adaptor `NSPasteboard` dengan pasteboard bernama (dalam platform/macos 170 lulus; nama tes di peta-tes L-09) | Uji-diri `clipboard` pada pasteboard **umum** dengan `TETITUTS_REQUIRE_TCC=1` butuh bundel bertanda tangan dan mungkin dialog izin pasteboard (`berizin.sh`). Pengumuman ulang setelah penanda asal: parsial (T-09) |
| L-10 | **lulus** | `cargo test --locked --test engine_sharing -- --ignored --test-threads=1 one_gib` = 1 lulus, 159 s (SHA-256 sumber = tujuan, loopback). Tes engine untuk zona drop A -> B, B -> C lewat hub (`file_target_to_target_is_relayed_by_the_hub`), multi-file, folder, kosong, Unicode, konflik, batal, kuota, resume, handle rendah ada di `engine_sharing` (31 lulus / 0 / 2 ignored pada integrasi G3; dalam 936 pada L-01). Laju terukur lewat harness L-14: 1 GiB = 127,9 s ~ 8,4 MB/s (identik debug dan release) | Catatan kinerja, bukan kegagalan: laju ~8 MB/s dan jeda ~35 s sebelum byte pertama (staging/hash di A), calon tiket P3. Nama Unicode lintas OS: normalisasi NFC minimal (T-10). Peer headless tidak punya jalur kirim berkas B -> C; buktinya tes engine |
| L-11 | **terblokir-manusia (H-3, H-1b)** | `paste-files.sh --check-prereqs` -> kode 3 dengan prasyarat. Tidak dijalankan | Salin/tempel berkas butuh pasteboard sistem, Finder, dan manusia |
| L-12 | **terblokir-manusia (H-1b)** | Bagian lulus lewat tes: IP/hostname manual, galat yang membedakan (parsial menurut peta-tes: tes eksplisit "habis waktu" ada sebagian) | Dua instans mDNS nyata (nama/`id` berbeda, abaikan iklan sendiri) butuh izin Jaringan Lokal. Abaikan iklan sendiri: tes unit `src/discovery.rs:806` `is_self_and_id8_of` (lulus dalam 936), tetapi belum dengan dua instans mDNS nyata. **KT-10** (`docs/kontrak/ketidakpastian.md`, izin Jaringan Lokal macOS 27): hasil nyata = bundel ad-hoc memicu dialog Jaringan Lokal **setiap peluncuran** karena izin terikat cdhash (`run-pair.sh --check`, `rincian/WS-60-bundel.md`); hasil Diizinkan/Ditolak menunggu H-1b |
| L-13 | **lulus** | `scripts/local/tailscale-local.sh`: `tailscale ip -4` = 100.126.20.119; `status --json` terurai (BackendState Running, HostName "Ahmad's MacBook Pro"); A mendengarkan, B `--pair-with 100.126.20.119:<port>`: `paired_a=1 paired_b=1`. Skrip mengurai JSON dengan python3. Parser engine terhadap CLI nyata diulang reviewer (salinan worktree): `tailscale::status()` = `state=Running detail=None`, alamat self 100.126.20.119 + IPv6, online, 6 peer (`RUN/review-WS-60.md`); tes unit `src/tailscale.rs` (~17) hanya memakai fixture | Hanya penguraian, pemilihan alamat, dan bind; lalu lintas dirutekan lokal, **tidak** lewat tailnet (Mac yang sama). H-5 terpenuhi |
| L-14 | **lulus** | Lihat tabel 3.3 (p95 0,6-0,7 ms debug dan 0,6 ms release, ambang 5 ms; under-load p95 0,2/0,4 ms, ambang 10 ms; 0 hilang, 0 ganda, 0 seq-gap) | Mode `--burst` p95 ~311-315 ms adalah antrean pemutaran, bukan latensi per event (dicatat apa adanya, bukan ambang). Soak 1 jam tidak dijalankan (bukan gerbang) |
| L-15 | **terblokir-manusia (H-3, H-1b)** | Tidak dijalankan. Prasyarat otomatisnya `run-pair.sh --check` (terblokir H-1b) | Tray, indikator "Dikendalikan oleh", Ambil alih, Kembali ke komputer ini, jendela ditutup tetap jalan: butuh bundel berjalan dan manusia. Pengulangan L-07/L-14 dengan bundel tersembunyi belum bisa |
| L-16 | bukan lingkup WS-60; WS-80 | - | - |
| L-17 | bukan lingkup WS-60; WS-80 | - | - |
| L-18 | **terblokir-manusia (H-1a, H-1b, H-4)** | Tidak dijalankan. Keputusan bawaan WS-75: **BERHENTI** sampai H-4 selesai | `platform/macos/examples/drag_probe_h4.sh` (10 percobaan per langkah) oleh manusia; lihat `docs/spike-drag-macos.md` |

Hasil tambahan (bukan butir L sendiri): `selftest.sh --allow-adhoc ui` pada bundel ad-hoc = **26 lulus / 0 gagal / 0 skip**, kode keluar 0
(fixtures, shell-start, mount:7 panel, state-snapshot, nav:7, event:6, pairing-prompt-from-connect, unmount, console-errors); tanpa dialog,
tanpa proses tersisa (`rincian/WS-60-bundel.md`). Itu bukan peluncuran normal: mode `--self-test ui` tidak memulai engine, mDNS, atau capture.

### Ambang yang belum ditetapkan pemilik produk

Latensi rute lambat dan p95 Wi-Fi/Tailscale tidak punya ambang tetap. Tidak ada pengukuran ini di lokal selain yang tercatat
di atas; yang ada adalah **angka aktual tanpa vonis**: L-14 pada loopback (bagian 3.3), L-10 ~8,4 MB/s loopback, dan L-13 yang
tidak melewati tailnet (tidak ada p95 Tailscale). Vonis rute nyata menunggu GF-PERF dan keputusan ambang.

## 3. Angka aktual

### 3.1 pair-restart (L-03: peer bertahan setelah restart), `scripts/local/pair-restart.sh`

Dijalankan 3x lewat `jalankan-aman.sh --label "WS-60/sonnet-dok" -- sh scripts/local/pair-restart.sh --wait-s 8`
dengan `HEADLESS_PEER=target/debug/examples/headless_peer` (debug). Alur: pairing dua peer (`--trust`/`--pair-with`, B di port tetap
acak), hentikan keduanya (SIGTERM), luncurkan ulang dengan `--dir` yang sama TANPA `--trust`/`--pair-with` (A `--focus` B + skrip
`down key 30`/`up key 30`); lalu kasus negatif: B dengan direktori baru (identitas baru) di port yang sama.

| jalan | pairing | peers.json | stop kedua | input diterima B setelah restart | "pairing refused" | negatif (B identitas baru, 8 s) | hasil |
|---|---|---|---|---|---|---|---|
| 1 | lulus | ada | lulus | key_down+key_up, 368,8 ms sejak start | tidak | tidak ada input (diblokir) | lulus |
| 2 | lulus | ada | lulus | 327,5 ms | tidak | diblokir | lulus |
| 3 | lulus | ada | lulus | 344,9 ms | tidak | diblokir | lulus |

Tidak ada proses `headless_peer` dan tidak ada direktori `tetituts-local.*` milik skrip tertinggal (`pgrep -fl headless_peer` kosong;
satu direktori kosong `tetituts-local.7AYAi1` bertanggal 21:12, lebih tua dari jalan ini, bukan milik skrip). Port acak 51361, 51381, 51395.
Batas: peer A hanya menyimpan alamat B saat pairing, jadi B harus memakai port tetap yang sama pada restart; dengan `--port 0` pairing
ulang atau port tetap diperlukan (didokumentasikan di `examples/headless_peer.rs`). Ini bukan bug yang ditemukan.

### 3.2 L-07 freeze (`rincian/WS-60-skrip.md`), debug, batas 2000 ms

| jalan | (a) A beku: tuts + tombol dilepas B | (a) lease berakhir di B | (b) B beku: A kembali lokal | (c) setelah SIGCONT |
|---|---|---|---|---|
| 1 | 517,6 ms | 518,4 ms (ended) | 897,0 ms (expired + focus_local) | lulus |
| 2 | 514,7 ms | 516,5 ms | 885,9 ms | lulus |
| 3 | 501,8 ms | 501,9 ms | 900,9 ms | lulus |

(a) 2/2 kontrol (key 224 dan button 0) dilepas; 0 dispatched baru dan 0 rekaman baru setelah SIGCONT A. (b) setelah SIGCONT B: 2 dispatched =
2 key_up/button_up (B melepas tuts yang tertahan), 0 tekan baru, 0 granted baru di A. Jam: `CLOCK_UPTIME_RAW`, sama dengan log latensi host.

### 3.3 L-14 latensi (`rincian/WS-60-harness.md`, `rincian/WS-60-skrip.md`)

Dua peer tanpa GUI, sumber berskrip 10000 event tekan/lepas (tanpa motion), `TETITUTS_LATENCY_LOG` di kedua sisi.
**Metode korelasi: ordinal (penyimpangan dari plan sub-tugas 7, yang menyebut pencocokan per `(lease, seq)`; WS-80 jangan menganggapnya setara).** Pengendali mencatat `input_in` tanpa lease/seq; tujuan mencatat `dispatched` dengan `(lease, seq)`. Hanya
`input_in` sesudah `granted` pertama di A dihitung; frame non-input (mis. `move_to`, dikenali dari rekaman B dengan `seq` sama) dikurangkan;
`input_in` ke-k dicocokkan dengan `dispatched` ke-k (aliran TLS berurutan); `seq` B diperiksa kontigu. **Pacing 1 ms**
(`--interval-us 1000` = 1000 event/s, arahan `wait-us` jadwal absolut tanpa drift). Hilang/ganda/seq-gap = 0 pada semua jalan di bawah.

| jalan | build | p50 | p95 | p99 | maks (ms) |
|---|---|---|---|---|---|
| 1 | debug | 0,2 | 0,6 | 0,8 | 7,1 |
| 2 | debug | 0,2 | 0,7 | 0,8 | 3,4 |
| 3 | debug | 0,2 | 0,6 | 0,8 | 2,3 |
| 1 | release | 0,2 | 0,6 | 0,8 | 3,8 |
| 2 | release | 0,2 | 0,6 | 0,8 | 1,7 |
| 3 | release | 0,2 | 0,6 | 0,8 | 2,1 |

Ambang p95 5 ms: lulus semua. **Under-load** (60000 event, berkas acak 1 GiB, transfer lengkap 1073741824 B, tumpang tindih terbukti):

| build | transfer | tumpang tindih event | event di jendela transfer | p50/p95/p99/maks di jendela (ms) | semua event p95 | hilang/ganda |
|---|---|---|---|---|---|---|
| debug | 127,9 s | 24,2 s | 24244 | 0,1 / 0,2 / 0,2 / 4,2 | 0,2 | 0 / 0 |
| release | 127,9 s | 57,6 s | 57563 | 0,1 / 0,4 / 0,6 / 12,4 | 0,4 | 0 / 0 |

Ambang p95 10 ms: lulus. Maks tunggal 12,4 ms (release) di atas 10 ms; ambang yang berlaku mengatur p95, jadi dicatat apa adanya.
Total waktu ~170 s (release) dan ~190 s (debug), di bawah batas 300 s skrip pengaman.

**Catatan burst.** Pemutaran lama (seluruh skrip sekaligus, `--burst`): 10000 event, p50 168-172 ms, p95 310-315 ms (314,5 pada ulangan
harness), maks ~325-330 ms, hilang/ganda/seq-gap 0. Itu antrean pemutaran (input_in span 35 ms, dispatched span 357-373 ms, layanan
~36 us/event debug), bukan latensi satu event; dengan `--events 100` burst p95 = 4,5 ms. Burst tidak dipakai sebagai bukti ambang.

### 3.4 L-10 dan L-13

- one_gib: `cargo test --locked --test engine_sharing -- --ignored --test-threads=1 one_gib` = 1 lulus dalam 159 s (`rincian/WS-60-L01.md` no. 5).
- Laju: 1 GiB loopback 127,9 s ~ 8,4 MB/s (debug = release), jeda ~35 s sebelum byte pertama (`rincian/WS-60-harness.md`).
- L-13: lihat tabel status; port A acak (65104 pada jalan tercatat).

## 4. Pemetaan tes lama -> baru (L-01)

Tabel ini memenuhi syarat plan L-01: 53 tes inti, 4 tes desktop, dan 6 tes JS lama tetap ada atau punya pengganti yang tercatat.
Sumber "tes lama" = tag git `baseline-plan-asal`. Rincian kerja: `RUN/rincian/WS-60-pemetaan-tes-lama.md` (Perbaikan 1, review D-1).

**Hasil: 53/53 inti, 9/9 desktop (termasuk 4 yang dihitung plan), 6/6 JS terpetakan; tidak ada tes lama yang tak terpetakan.**
- Inti: 52 nama sama (44 badan identik, 8 disesuaikan API) + 1 ditulis ulang (`tests/loopback_control.rs`).
- Desktop yang dihitung plan (4): `macos_input` setara; `main::group_placement...` **sebagian**; `peer::peer_fingerprint...` **sebagian** (huruf besar sengaja
  ditolak, K-5); `peer::pad_queue_overload...` **dihapus** bersama transport pad (WS-40). Lima tes desktop lain (tidak dikompilasi di Mac pada tag) setara.
- JS: 2 setara, 4 **sebagian** karena perubahan perilaku yang disengaja (K-33 `lan_browse` saat panel dipasang; `safeSnap` menjadi `snap`; pad dan poll lama dipindah ke engine).

Karena setiap tes lama punya pengganti atau alasan penghapusan yang tercatat, L-01 tetap `lulus`. Batas kejujuran: pengganti "sebagian" tidak
menguji perilaku lama yang sengaja diubah; kasus "penempatan kelompok keluar peta dibatalkan" tidak lagi ada sebagai satu tes JS (batas tata letak
divalidasi inti, `src/layout.rs` `validates_overlaps_sizes_bounds_and_scoped_identities`); bukti "dijalankan" bersifat per perintah, bukan per nama.

### 4.1 Hitungan terverifikasi

Perintah: `for f in $(git ls-tree -r --name-only baseline-plan-asal | grep '\.rs$'); do git show baseline-plan-asal:$f | grep -c '#\[test\]'; done` (+ pembacaan nama `fn` di bawah tiap `#[test]`), dan `grep -E "^test\("` pada `devices.test.js`.

| Kelompok | Hasil | Sama dengan plan? |
|---|---|---|
| Inti (`src/*.rs` + `tests/loopback_control.rs`) | **53** (ble_fragments 3, broadcast 5, clipboard 2, control_session 4, discovery 4, identity 2, layout 8, lease 5, pairing 4, transfer_channel 2, transfer_manifest 4, transfer_storage 5, transport 4, loopback_control 1) | ya |
| Desktop Rust (`desktop/src/*.rs`) | **9** ditulis di tag (macos_capture 2, macos_input 1, main 1, peer 2, windows_input 2, x11_input 1). Plan bilang 4 | lihat bawah |
| Di luar hitungan plan | `prototypes/windows/src/focus_keys.rs` 1 | dicatat |
| JS | `devices.test.js`: 4 `test()` (di tag: `prototypes/layout-editor/`); `geometry.test.js` dan `pointer.test.js`: skrip `assert` tanpa `test()` (11 assert / 1 skrip) = **4 + 2 = 6** | ya |

Mengapa plan menghitung 4 tes desktop, bukan 9: yang dikompilasi di macOS (host plan) hanyalah `macos_input` (1, `mod` ber-`cfg(target_os="macos")`), `main` (1) dan `peer` (2, tak bergerbang) = **4**. `windows_input` (2) dan `x11_input` (1) bergerbang `cfg(target_os = "windows"/"linux")` (`desktop/src/main.rs` tag, baris 10-16) sehingga tidak dikompilasi di Mac; `macos_capture` (2) tidak punya `mod macos_capture` di `main.rs` sama sekali (plan.md:152 juga menyebut ini). Tabel 2 memetakan SEMUA 9 (+1 prototype).

Jangkauan "Dijalankan di L-01" mengacu pada nomor perintah di `RUN/rincian/WS-60-L01.md`: #1 = `cargo test --all-targets --locked` (936/0/2 ignored; mencakup tes lib `src/*`, `tests/*`), #6 = `platform/macos` (170/0/2), #8 = `platform/windows` (25), #10 = `platform/linux` (41), #19/#20 = desktop (108 / 125 dengan `dev-hooks`), #24 = `node --test` 289 di 12 berkas, #28 = `prototypes/windows` 1. Log per-nama tes tidak tersimpan di RUN (hanya total, WS-60-L01.md "log mentah di scratchpad"); karena itu "Ya (#n)" = tes itu berada pada target yang dijalankan, tidak ada `#[ignore]`/`cfg` gerbang yang mengecualikannya (diperiksa dengan grep), dan perintah itu lulus; BUKAN bukti per-nama dari keluaran.

Catatan metodologi "badan identik": pembandingan memakai teks badan fungsi tes. Fungsi bantu/kode produksi yang dipanggilnya boleh berubah; tes identik berarti perilaku yang sama diuji terhadap kode saat ini dan lulus (#1).

### 4.2 Tabel inti (53)

| # | Tes lama | Pengganti (berkas:baris nama) | Setara? | Dijalankan di L-01? |
|---|---|---|---|---|
| 1 | `src/ble_fragments.rs::roundtrips_empty_single_and_multiple_fragments` | `src/ble_fragments.rs:145` `roundtrips_empty_single_and_multiple_fragments` | ya (badan tes identik dengan tag) | Ya (#1) |
| 2 | `src/ble_fragments.rs::rejects_bounds_order_and_wrong_lengths_then_resets` | `src/ble_fragments.rs:158` `rejects_bounds_order_and_wrong_lengths_then_resets` | ya (badan tes identik dengan tag) | Ya (#1) |
| 3 | `src/ble_fragments.rs::maximum_message_with_one_byte_payload_is_lazy` | `src/ble_fragments.rs:175` `maximum_message_with_one_byte_payload_is_lazy` | ya (badan tes identik dengan tag) | Ya (#1) |
| 4 | `src/broadcast.rs::selected_targets_get_only_the_chosen_input` | `src/broadcast.rs:236` `selected_targets_get_only_the_chosen_input` | ya (badan sama; ditambah satu input `MoveTo`) | Ya (#1) |
| 5 | `src/broadcast.rs::slow_and_disconnected_targets_detach_without_delaying_a_healthy_target` | `src/broadcast.rs:272` `slow_and_disconnected_targets_detach_without_delaying_a_healthy_target` | ya (badan tes identik dengan tag) | Ya (#1) |
| 6 | `src/broadcast.rs::takeover_and_local_stop_discard_queued_input_and_require_fresh_selection` | `src/broadcast.rs:289` `takeover_and_local_stop_discard_queued_input_and_require_fresh_selection` | ya (badan tes identik dengan tag) | Ya (#1) |
| 7 | `src/broadcast.rs::approval_and_capacity_bound_retained_generations` | `src/broadcast.rs:314` `approval_and_capacity_bound_retained_generations` | ya (badan tes identik dengan tag) | Ya (#1) |
| 8 | `src/broadcast.rs::queue_capacity_has_a_small_upper_bound` | `src/broadcast.rs:329` `queue_capacity_has_a_small_upper_bound` | ya (badan tes identik dengan tag) | Ya (#1) |
| 9 | `src/clipboard.rs::stale_apply_does_not_discard_newer_offer` | `src/clipboard.rs:432` `stale_apply_does_not_discard_newer_offer` | ya (perilaku sama; API `prepare/apply` berubah: argumen waktu, `apply` mengembalikan `Option<Publication>`) | Ya (#1) |
| 10 | `src/clipboard.rs::local_copy_permission_revocation_and_peer_revocation_invalidate` | `src/clipboard.rs:442` `local_copy_permission_revocation_and_peer_revocation_invalidate` | ya (perilaku sama; API disesuaikan: `set_permission(A,..)`, `revoke(A)`, `local_copy(1)`) | Ya (#1) |
| 11 | `src/control_session.rs::exact_wire_forms` | `src/control_session.rs:1076` `exact_wire_forms` | ya (badan sama; ditambah bentuk kawat `Input::MoveTo`) | Ya (#1) |
| 12 | `src/control_session.rs::heartbeat_replay_input_replay_and_pending_cleanup` | `src/control_session.rs:1161` `heartbeat_replay_input_replay_and_pending_cleanup` (nama ganda juga di :1372, modul lain; yang identik di :1161) | ya (badan tes identik dengan tag) | Ya (#1) |
| 13 | `src/control_session.rs::idle_deadline_or_takeover_releases_with_open_socket` | `src/control_session.rs:1202` `idle_deadline_or_takeover_releases_with_open_socket` | ya (badan tes identik dengan tag) | Ya (#1) |
| 14 | `src/control_session.rs::controller_end_cleans_up_and_malformed_or_disconnect_fails` | `src/control_session.rs:1249` `controller_end_cleans_up_and_malformed_or_disconnect_fails` | ya (badan tes identik dengan tag) | Ya (#1) |
| 15 | `src/discovery.rs::parses_manual_literals_dns_and_default_ports` | `src/discovery.rs:487` `parses_manual_literals_dns_and_default_ports` | ya (perilaku sama; tipe `Endpoint::Dns` -> `RouteTarget::Host`, `pc.example.` -> `pc.example`) | Ya (#1) |
| 16 | `src/discovery.rs::rejects_invalid_manual_endpoints` | `src/discovery.rs:520` `rejects_invalid_manual_endpoints` | ya (badan tes identik dengan tag) | Ya (#1) |
| 17 | `src/discovery.rs::maps_resolved_updates_and_withdrawals_without_multicast` | `src/discovery.rs:603` `maps_resolved_updates_and_withdrawals_without_multicast` | ya (badan sama; medan baru `id8: None`) | Ya (#1) |
| 18 | `src/discovery.rs::advertisements_follow_the_bound_address_and_port` | `src/discovery.rs:663` `advertisements_follow_the_bound_address_and_port` | ya (badan tes identik dengan tag) | Ya (#1) |
| 19 | `src/identity.rs::credential_roundtrip_rejects_truncated_records` | `src/identity.rs:137` `credential_roundtrip_rejects_truncated_records` | ya (badan tes identik dengan tag) | Ya (#1) |
| 20 | `src/identity.rs::only_independently_confirmed_peer_certificate_is_used` | `src/identity.rs:147` `only_independently_confirmed_peer_certificate_is_used` | ya (badan tes identik dengan tag) | Ya (#1) |
| 21 | `src/layout.rs::partial_contact_maps_both_directions_and_excludes_ends` | `src/layout.rs:364` `partial_contact_maps_both_directions_and_excludes_ends` | ya (badan tes identik dengan tag) | Ya (#1) |
| 22 | `src/layout.rs::vertical_contact_maps_into_portrait_display` | `src/layout.rs:390` `vertical_contact_maps_into_portrait_display` | ya (badan tes identik dengan tag) | Ya (#1) |
| 23 | `src/layout.rs::corner_touch_and_gap_produce_no_routes` | `src/layout.rs:407` `corner_touch_and_gap_produce_no_routes` | ya (badan tes identik dengan tag) | Ya (#1) |
| 24 | `src/layout.rs::same_device_seam_leaves_only_exposed_cross_device_segments` | `src/layout.rs:417` `same_device_seam_leaves_only_exposed_cross_device_segments` | ya (badan tes identik dengan tag) | Ya (#1) |
| 25 | `src/layout.rs::offline_positions_and_unplaced_monitors_are_preserved` | `src/layout.rs:448` `offline_positions_and_unplaced_monitors_are_preserved` | ya (badan tes identik dengan tag) | Ya (#1) |
| 26 | `src/layout.rs::coextensive_monitors_share_one_surface_and_prefer_online_identity` | `src/layout.rs:465` `coextensive_monitors_share_one_surface_and_prefer_online_identity` | ya (badan tes identik dengan tag) | Ya (#1) |
| 27 | `src/layout.rs::validates_overlaps_sizes_bounds_and_scoped_identities` | `src/layout.rs:493` `validates_overlaps_sizes_bounds_and_scoped_identities` | ya (badan tes identik dengan tag) | Ya (#1) |
| 28 | `src/layout.rs::entry_mapping_handles_extreme_logical_coordinates` | `src/layout.rs:528` `entry_mapping_handles_extreme_logical_coordinates` | ya (badan tes identik dengan tag) | Ya (#1) |
| 29 | `src/lease.rs::uncertain_press_or_release_blocks_dispatch_and_retains_cleanup` | `src/lease.rs:232` `uncertain_press_or_release_blocks_dispatch_and_retains_cleanup` | ya (badan tes identik dengan tag) | Ya (#1) |
| 30 | `src/lease.rs::expiry_is_exclusive_and_releases_only_owned_controls_once` | `src/lease.rs:253` `expiry_is_exclusive_and_releases_only_owned_controls_once` | ya (badan tes identik dengan tag) | Ya (#1) |
| 31 | `src/lease.rs::only_latest_challenge_renews_once_from_issue_time` | `src/lease.rs:275` `only_latest_challenge_renews_once_from_issue_time` | ya (badan tes identik dengan tag) | Ya (#1) |
| 32 | `src/lease.rs::takeover_and_replacement_reject_stale_frames_and_disconnects` | `src/lease.rs:292` `takeover_and_replacement_reject_stale_frames_and_disconnects` | ya (badan tes identik dengan tag) | Ya (#1) |
| 33 | `src/lease.rs::lease_ids_do_not_roll_over` | `src/lease.rs:339` `lease_ids_do_not_roll_over` | ya (badan tes identik dengan tag) | Ya (#1) |
| 34 | `src/pairing.rs::approval_requires_local_window_and_returns_exact_der_once` | `src/pairing.rs:783` `approval_requires_local_window_and_returns_exact_der_once` | ya (badan tes identik dengan tag) | Ya (#1) |
| 35 | `src/pairing.rs::denial_expiry_and_replacement_invalidate_old_prompts` | `src/pairing.rs:802` `denial_expiry_and_replacement_invalidate_old_prompts` | ya (badan tes identik dengan tag) | Ya (#1) |
| 36 | `src/pairing.rs::deny_applies_only_to_the_current_unexpired_prompt` | `src/pairing.rs:824` `deny_applies_only_to_the_current_unexpired_prompt` | ya (badan tes identik dengan tag) | Ya (#1) |
| 37 | `src/pairing.rs::malformed_sizes_close_the_window` | `src/pairing.rs:841` `malformed_sizes_close_the_window` | ya (badan tes identik dengan tag) | Ya (#1) |
| 38 | `src/transfer_channel.rs::accepts_only_complete_verified_ranges_before_end` | `src/transfer_channel.rs:392` `accepts_only_complete_verified_ranges_before_end` | ya (badan sama; hash `digest` -> `Sha256::digest`) | Ya (#1) |
| 39 | `src/transfer_channel.rs::resumes_after_authorization_is_withdrawn_on_bound_tls` | `src/transfer_channel.rs:422` `resumes_after_authorization_is_withdrawn_on_bound_tls` | ya (badan sama; hash `digest` -> `Sha256::digest`) | Ya (#1) |
| 40 | `src/transfer_manifest.rs::accepts_empty_nested_unicode_and_explicit_directories` | `src/transfer_manifest.rs:624` `accepts_empty_nested_unicode_and_explicit_directories` | ya (badan tes identik dengan tag) | Ya (#1) |
| 41 | `src/transfer_manifest.rs::rejects_traversal_absolute_and_bad_components` | `src/transfer_manifest.rs:636` `rejects_traversal_absolute_and_bad_components` | ya (badan tes identik dengan tag) | Ya (#1) |
| 42 | `src/transfer_manifest.rs::rejects_windows_reserved_names_and_collisions` | `src/transfer_manifest.rs:661` `rejects_windows_reserved_names_and_collisions` | ya (badan tes identik dengan tag) | Ya (#1) |
| 43 | `src/transfer_manifest.rs::enforces_count_depth_and_size_boundaries` | `src/transfer_manifest.rs:704` `enforces_count_depth_and_size_boundaries` | ya (badan tes identik dengan tag) | Ya (#1) |
| 44 | `src/transfer_storage.rs::resumes_in_sequence_and_publishes_one_verified_tree` | `src/transfer_storage.rs:1017` `resumes_in_sequence_and_publishes_one_verified_tree` | ya (badan tes identik dengan tag) | Ya (#1) |
| 45 | `src/transfer_storage.rs::rejects_invalid_quota_digest_and_cleans_cancelled_receives` | `src/transfer_storage.rs:1064` `rejects_invalid_quota_digest_and_cleans_cancelled_receives` | ya (badan tes identik dengan tag) | Ya (#1) |
| 46 | `src/transfer_storage.rs::bounds_implicit_directories_before_opening_destination` | `src/transfer_storage.rs:1106` `bounds_implicit_directories_before_opening_destination` | ya (badan tes identik dengan tag) | Ya (#1) |
| 47 | `src/transfer_storage.rs::rejects_links_and_stays_with_the_selected_directory_handle` | `src/transfer_storage.rs:1127` `rejects_links_and_stays_with_the_selected_directory_handle` | ya (badan tes identik dengan tag) | Ya (#1) |
| 48 | `src/transfer_storage.rs::rejects_aliases_on_volumes_that_equate_unicode_spellings` | `src/transfer_storage.rs:1152` `rejects_aliases_on_volumes_that_equate_unicode_spellings` | ya (badan tes identik dengan tag) | Ya (#1) |
| 49 | `src/transport.rs::one_listener_negotiates_both_channels_and_exchanges_frames` | `src/transport.rs:847` `one_listener_negotiates_both_channels_and_exchanges_frames` | ya (badan tes identik dengan tag) | Ya (#1) |
| 50 | `src/transport.rs::data_binding_must_match_offer_and_exact_control_connection` | `src/transport.rs:894` `data_binding_must_match_offer_and_exact_control_connection` | ya (badan tes identik dengan tag) | Ya (#1) |
| 51 | `src/transport.rs::rejects_unpaired_client` | `src/transport.rs:1364` `rejects_unpaired_client` | ya (badan tes identik dengan tag) | Ya (#1) |
| 52 | `src/transport.rs::checks_frame_sizes_before_reading_payload` | `src/transport.rs:1388` `checks_frame_sizes_before_reading_payload` | ya (badan tes identik dengan tag) | Ya (#1) |
| 53 | `tests/loopback_control.rs::two_authenticated_endpoints_discard_input_after_receiver_timeout` | `tests/loopback_control.rs:162` `target_expiry_releases_held_keys_and_refuses_later_input` (juga :149 `input_is_applied_while_the_lease_lives`, :203 `late_input_alone_expires_the_lease_and_is_not_applied`, :229 `controller_returns_local_when_the_target_stops_answering`). Nama lama sudah tidak ada (`git log -S` -> ditulis ulang di 8632d4d WS-30) | ya, perilaku sama dan lebih lengkap: Down diterapkan, lease habis melepas tuts yang dipegang (`delivered == [Down, Up]`), input yang sudah antre sesudah kedaluwarsa ditolak. Beda: tes lama memakai penanda bingkai buatan di atas TLS+TCP dan `Receiver` langsung; yang baru memakai protokol lease nyata (`ControllerLease`/`TargetLease`) di atas `tcp_connection_pair` (TLS sungguhan lewat TCP 127.0.0.1, `src/testkit/net.rs:100`) dengan jam manual | Ya (#1, biner `loopback_control`, 4 tes) |

### 4.3 Tabel desktop (9 + 1 prototype)

Semua modul asal (`desktop/src/{macos_capture,macos_input,peer,windows_input,x11_input}.rs`) dihapus di d95d2d4 (WS-40); `main.rs::tests` diganti. Rujukan WS-40: `RUN/rincian/WS-40-pemetaan-tes.md` bagian C (diperiksa ulang, semua baris:nama di bawah dicek dengan grep).

Kolom "tag-di-Mac": hanya `macos_input`, `main`, `peer` (= 4 yang dihitung plan) dikompilasi/dijalankan di Mac pada tag; sisanya tidak.

| # | Tes lama (dikompilasi di Mac pada tag?) | Pengganti (berkas:baris nama) | Setara? | Dijalankan di L-01? |
|---|---|---|---|---|
| 1 | `desktop/src/macos_input.rs::translation_and_permission_are_fail_closed` (ya, 1 dari 4) | `platform/macos/src/keymap.rs:124` `translation_is_fail_closed` (keycode/tombol/modifier tak dikenal -> `None`) + `platform/macos/src/inject.rs:1515` `input_arm_is_fail_closed_without_permission` (arm tanpa izin gagal `PermissionDenied`) | ya (dua bagian lama dipecah ke dua tes; `dispatch` tanpa izin kini ditutup di arm yang gagal) | Ya (#6, `platform/macos`; cabang izin bergantung TCC mesin: tanpa izin -> galat, dengan izin -> `arm` Ok) |
| 2 | `desktop/src/macos_capture.rs::rejects_invalid_native_codes_and_extra_buttons` (TIDAK: tanpa `mod`, tidak dikompilasi) | `platform/macos/src/keymap.rs:285` `decode_rejects_invalid_native_codes` (`usage_for(0/-1/65536/65535)`) + `platform/macos/src/capture.rs:1434` `input_rejects_invalid_native_codes_and_extra_buttons` (tombol ekstra 3,4,31,-1 ditolak) | ya | Ya (#6) |
| 3 | `desktop/src/macos_capture.rs::denied_permission_never_installs_a_tap` (TIDAK) | `platform/macos/src/capture.rs:1951` `input_denied_permission_never_installs_a_tap` (tanpa izin: `start` gagal `PermissionDenied`; dengan izin: tap listen-only dipasang dan dihentikan) | ya | Ya (#6; cabang mana yang jalan bergantung izin Input Monitoring mesin) |
| 4 | `desktop/src/main.rs::group_placement_preserves_monitor_spacing_and_rejects_outside_map` (ya) | `desktop/ui-tests/geometry.test.mjs:24` "legacy snap(pair, 'b'): kelompok b menempel ke a" (kelompok bergeser utuh, jarak antar-monitor terjaga) + `desktop/ui-tests/pointer.test.mjs:137` "drag kelompok dengan skala 0,5 ... semua monitor bergerak sama"; "tolak di luar peta": `src/layout.rs:493` `validates_overlaps_sizes_bounds_and_scoped_identities` (inti, validasi batas) | **sebagian**: fungsi `place()` Rust dan UI "geser kelompok ke koordinat" dihapus (penempatan kini lewat drag/snap di JS + validasi tata letak di inti). Tidak tercakup: penolakan eksplisit "penempatan seluruh kelompok yang keluar peta dibatalkan tanpa efek" sebagai satu kasus (geometry.test.mjs:40 hanya mengecek snap di batas kanvas) | Ya (#24 untuk JS; #1 untuk `src/layout.rs`) |
| 5 | `desktop/src/peer.rs::pad_queue_overload_prevents_further_input_and_signals_stop` (ya) | **dihapus**: antrean "pad" uji transport lama (`peer.rs`, `start_peer`/`send_test_input`) dihapus bersama jalur lama (WS-40 S1/S2, d95d2d4; WS-40-pemetaan-tes.md C). Tidak ada pengganti 1:1. Terdekat (batas antrean, bukan setara): `src/broadcast.rs:329` `queue_capacity_has_a_small_upper_bound` | dihapus (modul dihapus oleh keputusan WS-40; backpressure kini di engine/sesi) | n/a (tes tak ada); terdekat Ya (#1) |
| 6 | `desktop/src/peer.rs::peer_fingerprint_requires_the_full_sha256_value` (ya) | `desktop/src/hex_arg.rs:48` `accepts_lowercase_hex_of_exact_length` + `:56` `rejects_bad_ids` (terlalu pendek/panjang, non-hex, huruf besar, bukan string ditolak) + `desktop/src/main.rs:452` `peer_and_offer_ids_are_validated_hex` (di batas perintah IPC) | **sebagian**: validasi panjang penuh dan non-hex tetap; BEDA SENGAJA: lama menerima campur huruf besar-kecil ("aF") dan memberi `[u8;32]` sidik jari; baru hanya huruf kecil dan berupa `device_id` hex 64 / `offer_id` hex 32 (K-5) | Ya (#19, #20; `hex_arg` dan `main.rs` tes) |
| 7 | `desktop/src/windows_input.rs::translates_extended_keys_and_skips_unowned_cleanup` (tidak, `cfg(windows)`) | `platform/windows/src/inject.rs:277` `translates_extended_keys_and_skips_unowned_cleanup` (nama sama; Up tanpa Down tak mengirim apa pun) | ya | Ya, di host Mac: modul tidak digerbangi `cfg` (`platform/windows/src/inject.rs:264`), jalan di #8 (25 tes) sebagai tes host-agnostik; BUKAN dijalankan di Windows nyata. Kompilasi lintas target: #14 |
| 8 | `desktop/src/windows_input.rs::scroll_keeps_direction_and_omits_zero_axes` (tidak) | `platform/windows/src/scroll.rs:84` `scroll_keeps_direction_and_omits_zero_axes` | ya | Ya di Mac (#8), tak digerbangi `cfg` (scroll.rs:4); bukan di Windows nyata |
| 9 | `desktop/src/x11_input.rs::translates_only_local_displays_and_supported_controls` (tidak, `cfg(linux)`) | `platform/linux/src/x11/mod.rs:100` `translates_only_local_displays` (`local_display`, ditambah `unix:3`, `:99999`, kosong) + `:118` `motion_delta_clamps` + `platform/linux/src/x11/keymap.rs:89` `known_anchors` (AC01/UP/RWIN, `key_name`) + `:122` `buttons_swap_middle_and_right` + `platform/linux/src/x11/scroll.rs:57` `whole_notches_map_to_buttons` (+ `:85` `capped_and_extra_dropped`) | ya (dipecah; `scroll_steps` diganti `ScrollAccum` dengan sisa terakumulasi, jadi nilai persisnya berbeda, perilaku arah/batas 8 tetap diuji) | Ya di Mac (#10, 41 tes; `x11/*` tak digerbangi `cfg`); bukan di Linux nyata. Kompilasi Linux: #15, #16 |
| 10 | (di luar hitungan plan) `prototypes/windows/src/focus_keys.rs::release_requires_a_fresh_press_since_the_last_reset` | tetap ada, tak berubah: `prototypes/windows/src/focus_keys.rs:29` `release_requires_a_fresh_press_since_the_last_reset` | ya | Ya (#28, `cargo test prototypes/windows`, 1 tes) |

### 4.4 Tabel JS (6 = 4 `test()` + 2 skrip `assert`)

Berkas lama `prototypes/layout-editor/{devices,geometry,pointer}.test.js` tidak ada lagi (direlokasi/dihapus WS-02/WS-40: `ls prototypes/layout-editor` kini hanya `README.md`). Tiga berkas legacy sempat dipindah ke `desktop/ui-tests/legacy/` lalu dihapus WS-40 (rujukan: `RUN/rincian/WS-40-pemetaan-tes.md` A/B). Dua `.mjs` baru berasal dari WS-51. Semua nama tes di bawah dicek dengan grep di `desktop/ui-tests/*.mjs`.

| # | Tes lama | Pengganti (berkas:baris nama) | Setara? | Dijalankan di L-01? |
|---|---|---|---|---|
| 1 | `devices.test.js` test() "Tauri device pad sends nothing until focused" | Pad uji tidak ada lagi. Perilaku "tak ada input sebelum pengendalian aktif" kini di engine: `src/control_session.rs:1964` `request_while_requested_or_active_is_busy_and_abandon_goes_stale`, `:1633` `stale_ids_and_wrong_connection_close`, `src/lease.rs:292` `takeover_and_replacement_reject_stale_frames_and_disconnects`; UI: `desktop/ui-tests/devices.test.mjs:257` "bukan pengendali: petunjuk tampil dan reject bukan_pengendali", `:216` "aksi peer memakai argumen K-5" | sebagian (perilaku inti dipindah ke engine; UI pad hilang sengaja: input hanya lewat lease/capture) | Ya (#1 inti, #24 JS) |
| 2 | `devices.test.js` test() "Escape drops queued input and ignores an in-flight poll after stop" | Chord kembali-ke-lokal: `platform/macos/src/capture.rs:1620` `input_chord_is_detected_and_its_key_swallowed_in_suppress`, `:2206` `input_chord_tail_swallows_autorepeat_then_up_then_ends`; `src/router.rs:3013` `chord_in_remote_releases_sent_keys_then_ends_lease`, `:3737` `chord_in_broadcast_releases_modifiers_then_ends_every_lease`. Jawaban basi: `desktop/ui-tests/shell.test.mjs:93` "state.start: event yang tiba sebelum snapshot tidak tertimpa snapshot lama", `:111` "state.start ulang: snapshot start() lama dibuang"; `devices.test.mjs:454` "M-3: dua perubahan izin beruntun tanpa update ..." (state basi); tombol kembali-lokal `devices.test.mjs:216` | sebagian (tiga potongan perilaku tersebar; poll/queue pad lama tak ada lagi; tidak ada satu tes tunggal "Escape + poll basi") | Ya (#6 macOS, #1 engine, #24 JS) |
| 3 | `devices.test.js` test() "LAN discovery starts only on click and selection only fills endpoint" | `desktop/ui-tests/connect.test.mjs:398` "LAN: lan_browse on/off; Pasangkan memakai alamat pertama; unmount melepas listener", `:427` "LAN: lan_browse gagal tampil di section, tidak melempar"; `devices.test.mjs:244` "Pasangkan kandidat: ip, ble, tanpa alamat disabled", `:178` "panel dibiarkan terbuka tidak memanggil pairing_open; klik memanggil sekali" | sebagian: memilih kandidat tidak memulai koneksi tetap diuji; BEDA SENGAJA (K-33): `lan_browse {on:true}` kini berjalan sejak panel Sambung dipasang, bukan "hanya saat klik" (connect.test.mjs:400 mengunci perilaku baru). Perilaku lama "mulai hanya saat klik" tidak dipertahankan (tercatat juga sebagai calon tiket P3 di papan WS-60: mDNS browse saat panel tersembunyi) | Ya (#24) |
| 4 | `devices.test.js` test() "Quartz wheel direction is inverted into HID scroll direction" | `platform/macos/src/inject.rs:1284` `input_wheel_direction_matches_k1`; `platform/macos/src/capture.rs:2029` `input_scroll_continuous_uses_points_and_ignores_line_deltas`, `:2051` `input_scroll_remainder_is_signed_and_carried`; `platform/macos/src/selftest/input.rs:1581` `input_scroll_direction_follows_k1`; `platform/windows/src/scroll.rs:84` `scroll_keeps_direction_and_omits_zero_axes` | ya (dipindah ke adaptor; konvensi K-1 positif vertikal = atas) | Ya (#6 macOS; #8 windows di host Mac) |
| 5 | `geometry.test.js` (skrip `assert`: 4 asersi `contacts`, 2 `collisions`, 1 `snap` kelompok, `safeSnap` boundary, `safeSnap` blocked) | `desktop/ui-tests/geometry.test.mjs:14` "legacy collisions: x 99 bentrok, tepi bersentuhan tidak"; `:24` "legacy snap(pair, 'b'): kelompok b menempel ke a"; `:40` "legacy safeSnap boundary (kini snap)"; `:49` "legacy safeSnap blocked (kini snap)"; `contacts`: `:10` (mengunci bahwa fungsi kontak sengaja tidak ada) + perhitungan kontak/rute dipindah ke inti Rust: `src/layout.rs:364` `partial_contact_maps_both_directions_and_excludes_ends`, `:407` `corner_touch_and_gap_produce_no_routes`, `:417` `same_device_seam_leaves_only_exposed_cross_device_segments`, `:448` `offline_positions_and_unplaced_monitors_are_preserved` | collisions, snap kelompok: ya. contacts: ya via inti (offline/perangkat sama dicakup layout.rs:417,448). **safeSnap: sebagian dan perilaku SENGAJA berubah**: lama `safeSnap` mengembalikan susunan tak berubah di kasus boundary dan blocked; baru `snap` mengembalikan `{dx:5,dy:0}` (boundary) dan `{0,0}` (blocked); pembuangan hasil yang keluar kanvas 900x500 tidak diuji lagi di JS | Ya (#24, `geometry.test.mjs`; #1 untuk `src/layout.rs`) |
| 6 | `pointer.test.js` (skrip `assert`: kepemilikan pointer, Escape, lostpointercapture, tombol Batal) | `desktop/ui-tests/pointer.test.mjs:46` "dua pointer: hanya pointer pertama memiliki drag ...", `:61` "Escape membatalkan drag dan mengembalikan posisi", `:75` "lostpointercapture mengakhiri drag ...", `:87` "tombol Batal mengakhiri drag ..." (+ tambahan di luar lama: `:100`, `:118`, `:129`, `:137`, `:148`, `:158`) | ya (empat blok asersi lama = empat tes baru) | Ya (#24, `pointer.test.mjs`) |

Ringkasan #24: `node --test --test-concurrency=1 desktop/ui-tests/*.test.mjs` = 289 lulus / 0 gagal dalam 12 berkas (harness.mjs bukan tes). Satu-satunya tes JS lama yang dijalankan "dari lokasi baru" ialah yang berada di `desktop/ui-tests/`.

### 4.5 TIDAK TERPETAKAN

Tidak ada tes tanpa pengganti DAN tanpa alasan penghapusan sah. Butir yang harus dibaca jujur (semuanya punya alasan tercatat, tetapi pengganti tidak penuh):
- Desktop #5 (`pad_queue_overload...`): dihapus, tidak ada pengganti. Alasan sah: modul transport pad uji dihapus oleh WS-40; tidak ada tiket terbuka.
- Desktop #4 (`group_placement...`): hanya sebagian (penempatan kelompok berubah dari fungsi Rust ke drag/snap JS; kasus "tolak di luar peta" tidak lagi ada sebagai satu tes).
- Desktop #6 (`peer_fingerprint...`): sebagian; campur huruf besar-kecil sekarang sengaja ditolak.
- JS #1, #2, #3 sebagian (perilaku dipindah/diubah sengaja; K-33 untuk #3). JS #5: `safeSnap` sengaja menjadi `snap` (perilaku batas/blokir berubah).
- Bukti per-nama dari keluaran L-01 tidak ada di RUN (hanya total per perintah). Tidak ada perbaikan yang dibutuhkan, tetapi bila Opus menginginkan bukti per-nama: jalankan `cargo test ... -- --list` atau ulangi dengan `--nocapture`; tidak dijalankan pada Perbaikan 1.
- Tes yang di host Mac tidak mewakili OS-nya: desktop #7, #8 (Windows) dan #9 (Linux) hanya dijalankan sebagai tes host-agnostik di Mac, bukan di Windows/Linux nyata; kompilasi lintas target lulus (#14-#16).
- Tidak ada `#[ignore]` di antara 53 tes inti/desktop pengganti; dua `ignored` di #1 adalah tes lain (`engine_sharing`: 1 GiB dan relay 32 s; `WS-60-peta-tes.md`).

## 5. Langkah manusia

Semua perintah dari root worktree. **Jangan menjalankan dua langkah GUI bersamaan**; semua skrip memegang kunci GUI
(`${TMPDIR}/tetituts-gui.lock`, gagal cepat kode 2 bila dipegang proses hidup lain).

**Keselamatan (wajib sebelum uji capture/injeksi):** buka terminal KEDUA (atau SSH) lebih dulu. Uji capture tahan memakai
`TETITUTS_CAPTURE_MAX_SECS=20` (watchdog otomatis mengembalikan input) dan chord darurat. Bila input tetap terkunci, dari terminal kedua:
`pkill -CONT tetituts-desktop; pkill tetituts-desktop`. Port 47391 dan 24832 jangan dipakai skrip uji.

- **H-1a** (identitas, sekali): `sh desktop/packaging/create-dev-identity.sh`. Dialog Keychain: pilih Always Allow. Cek:
  `security find-identity -v -p codesigning` memuat "Tetituts Local Dev" (rincian: `desktop/packaging/README.md`, bagian H-1a).
- **H-1b** (izin): `sh scripts/local/berizin.sh --grant` memasang bundel bertanda tangan ke `~/Applications/Tetituts-dev` dan mencetak langkah:
  aktifkan Tetituts (`local.tetituts.desktop`) di Pengaturan Sistem > Privasi & Keamanan > Aksesibilitas, Pemantauan Input, Jaringan Lokal;
  izinkan akses pasteboard bila diminta; setujui dialog Keychain. Izin melekat pada id bundel + identitas, jadi bertahan untuk bundel berikutnya.
- **`TETITUTS_NO_DISCOVERY=1` (K-36/K-43, env dev-hooks):** mematikan `lan_browse` dari UI (browse mDNS saat panel Sambung dipasang). Tanpa env itu,
  peluncuran bundel memicu dialog Jaringan Lokal macOS (H-1b). `TETITUTS_NO_DISCOVERY` dibaca dari env proses aplikasi, dan `open` biasa tidak meneruskan env shell;
  karena itu `run-pair.sh` (profil `a`/`b`) dan `paste-files.sh` (profil `b`) meluncurkan lewat `desktop/packaging/run-profile.sh`, yang memakai `open -n --env VAR=nilai ...`.
  Bila meluncurkan bundel dev-hooks sendiri untuk uji tanpa pengawasan: `open -n --env TETITUTS_NO_DISCOVERY=1 <Tetituts.app> --args --profile <nama> --port <port>`
  (atau jalankan `Tetituts.app/Contents/MacOS/tetituts-desktop` langsung dengan env itu). Hanya nilai persis `1` yang berlaku. Iklan mDNS saat listening belum
  terbukti bebas dialog, jadi gerbang H-1b di `run-pair.sh` (butuh `TETITUTS_LAN_GRANTED=1`) tetap dipertahankan.
- **Butir berizin otomatis (satu perintah):** `sh scripts/local/berizin.sh` (opsi `--skip-build`, `--report [berkas]`). Menjalankan `selftest.sh`
  untuk `input` (L-04), `capture` (L-05 otomatis), `clipboard` (L-09 umum), masing-masing `TETITUTS_REQUIRE_TCC=1`, lalu
  `TETITUTS_LAN_GRANTED=1 sh scripts/local/run-pair.sh --check --skip-build`. Ringkasan lulus/gagal per butir ditulis ke
  `target/local-report/berizin-<waktu>.txt` (+ `*.log` mentah). `run-pair.sh --start`/`--stop` untuk pasangan bundel berjalan (`--with-c` peer headless).
- **H-3** (daftar periksa manual, di depan layar, bundel `a`/`b` berjalan lewat `sh scripts/local/run-pair.sh --start`; hentikan dengan `--stop`):
  - L-03 UI: pairing dari panel Sambung antara profil `a` dan `b`, kode 6 digit sama di kedua jendela; uji tolak; jendela kedaluwarsa; restart `a`/`b` dan
    peer tetap ada.
  - L-05: tahan huruf lalu lintasi tepi, aplikasi lokal menerima pasangan tekan/lepas utuh; chord darurat; watchdog 20 s.
  - L-06: ketik di `a`, TextEdit pada `b` menerima tepat satu kali per tuts.
  - L-08: editor tata letak dengan monitor nyata + perangkat `b`: drag, snap, Terapkan, Batal, pulih setelah restart, perangkat offline tetap di peta.
  - L-11: `sh scripts/local/paste-files.sh` (cek dulu `--check-prereqs`); setelah "Siap ditempel" tempel di Finder ke folder kosong, skrip membandingkan SHA-256.
  - L-15: tray, indikator "Dikendalikan oleh", Ambil alih, Kembali ke komputer ini, jendela ditutup aplikasi tetap jalan.
  - Uji kunci layar: kunci layar (`Locked`) lalu buka (`Unlocked`) selama `b` dikendalikan; input terlepas dan tidak tersangkut.
- **H-4** (drag, L-18; langkah TERPISAH): `bash platform/macos/examples/drag_probe_h4.sh --replace`. Skrip ini membungkus probe drag sebagai bundel
  `local.tetituts.desktop` yang sama dan menimpanya (bundel lama dicadangkan); jalankan `sh scripts/local/berizin.sh` lagi sesudahnya untuk memulihkan bundel desktop.
- **H-5** (Tailscale): **sudah** (`tailscale ip -4` = 100.126.20.119); dibuktikan di L-13.
- Bukti tanpa izin yang dapat diulang kapan pun: `sh scripts/local/freeze.sh --report`, `sh scripts/local/latency.sh --report` (berkas opsional;
  bawaan `target/local-report/<skrip>-<waktu>.txt`, jalurnya dicetak sebagai `laporan=`), `sh scripts/local/run-pair.sh --check`,
  `sh scripts/local/pair-restart.sh`, `sh scripts/local/tailscale-local.sh`; semuanya lewat `~/.claude/skills/orchestrator/jalankan-aman.sh`
  bila dijalankan oleh agen.

## 6. Tiket

| Tiket | Prioritas | Pemilik | Status | Catatan |
|---|---|---|---|---|
| K30-P10 (T-02) | P2 | WS-10 + WS-30 | **diperbaiki** | `Connection::poll_frame` + pekerja pair mengamati selama dialog SAS; dialog lawan tertutup < 1 s; `rincian/WS-60-k30p10.md` |
| T-01 | - | WS-03 | **diperbaiki** | `run-profile.sh` menolak `.`, `..`, awalan `-`, `default`, > 32 karakter; `test-launch.sh` 73/73 (67/73 sebelum perbaikan) |
| L14-HARNESS | - | WS-30 | **diperbaiki** | `wait-us` dan `clip-files` di `headless_peer`; izin pairing headless diperluas (clip + files_send/receive, hanya dev-hooks); WS-30 sebaiknya menyetujui |
| mDNS browse saat panel dipasang | P3 (diusulkan P2 oleh sub-tugas bundel karena memblokir uji otomatis L-03/L-08/L-15) | WS-74 (`connect.js` di G-5; asal WS-53) | terbuka | `desktop/ui/panels/connect.js:500` memanggil `lan_browse(true)` saat mount walau panel tersembunyi; Settings tanpa sakelar discovery (K-7). Dialog Jaringan Lokal setiap peluncuran. Usul: browse hanya saat terlihat dan/atau env dev-hooks `TETITUTS_NO_DISCOVERY`. Memaksa langkah manusia H-1b. Alasan P3, bukan P2: fitur penemuan berfungsi (dialog adalah perilaku OS yang sah; K-33 sengaja browse saat panel dipasang), dan hanya uji otomatis tanpa pengawasan yang terhalang, bukan fitur L. Papan: `TIKET [WS-60] → WS-74` |
| Laju 1 GiB loopback | P3 | WS-31 (pemilik terakhir `src/engine/sharing.rs`; sertakan WS-15 bila akar di `transfer_channel`) | keterbatasan (WS-80 K-16: tidak diperbaiki, lihat `docs/laporan-akhir.md`) | ~8,4 MB/s (debug = release) dan jeda ~35 s sebelum byte pertama; dugaan batas laju bukan CPU; tidak memblokir L-10. dikerjakan atas tiket oleh pemilik G-5 berkas itu bila ada dan bila perubahannya memenuhi syarat bendera G-5; bila pemilik tidak dijalankan lagi (mis. WS-76 tidak berjalan), jatuh ke WS-80 (G-6) |
| Log latensi tak di-flush saat idle | P3 | WS-30 (pemilik terakhir `src/engine/control.rs`; perbaikan cukup di balik `dev-hooks`) | selesai (WS-80 K-17: `flush()` di `LatencyLog::record`, `src/engine/control.rs`, hanya `dev-hooks`) | ekor baris panas tertahan di BufWriter; siasat skrip: SIGSTOP/SIGCONT B sebelum analisis. dikerjakan atas tiket oleh pemilik G-5 berkas itu bila ada dan bila perubahannya memenuhi syarat bendera G-5; bila pemilik tidak dijalankan lagi (mis. WS-76 tidak berjalan), jatuh ke WS-80 (G-6) |
| `dev-hooks-active.json` tak dihapus | P3 | WS-40 (`desktop/src/dev_hooks.rs`) + WS-30 (`examples/headless_peer.rs`) | terbuka | berkas penanda tersisa saat keluar |
| N-1: dialog lokal basi 120 s bila lawan sudah Confirm lalu putus | P3 | WS-30 (`src/engine/net.rs`) | **diperbaiki** (Perbaikan 1) | antrean frame tertahan (maks 8) + pengamatan berlanjut; EOF/galat menutup dialog segera; tes regresi gagal tanpa perbaikan (`rincian/WS-60-n1n2.md`) |
| N-2: `into_nonblocking` membuang byte parsial | P3 | WS-10 (`src/transport.rs`) | **diperbaiki** (Perbaikan 1) | menolak dengan `InvalidData` bila ada byte parsial; tes regresi gagal tanpa penjaga |
| `run-pair.sh --check` meninggalkan kunci GUI dan `$WORK` saat keluar bukan-nol | P3 | WS-60 (`scripts/local/run-pair.sh`) | **diperbaiki** (Perbaikan 1) | trap EXIT berhenti di `(exit $_x)` karena `set -e` sebelum `lib_cleanup`; kini `set +e` dulu. Diamati: kunci tertinggal sesudah jalan kode 3, hilang sesudah perbaikan |
| E-2: batas antrean `PAIR_HELD_MAX = 8` tidak dijaga tes | P3 | WS-30 (`src/engine/net.rs`) | **diperbaiki** (Perbaikan 2) | tes `engine::net::tests::flood_of_pair_frames_during_the_dialog_fails_the_session`: B mengirim 9 `Confirm` saat A di dialog SAS -> A `[(false, "failed")]` dalam < 4 s, tanpa pairing, sesi masuk dibebaskan. Mutasi `usize::MAX` dan `>` (salinan APFS) -> FAILED ("pairing tidak selesai", 10 s) |
| E-3: `run-pair.sh --stop` bisa membunuh proses lain yang argumennya memuat jalur repo (pid dipakai ulang) | P3 | WS-60 (`scripts/local/run-pair.sh`) | **diperbaiki** (Perbaikan 2) | `track` menyimpan `ps -o lstart=` per pid; `ours()` mensyaratkan lstart sama DAN command persis `/Tetituts.app/Contents/MacOS/tetituts-desktop --profile`, `/headless_peer* --profile c`, atau `sleep 86400` (peka huruf). Uji `sh scripts/local/test-run-pair-ours.sh` 6/6 lulus; dengan `ours()` lama 4/6 GAGAL |
| N-c: `run-pair.sh --start` gagal di tengah meninggalkan a/b hidup tanpa kunci GUI | P3 | WS-60 (`scripts/local/run-pair.sh`) | **diperbaiki** (Perbaikan 2) | trap `stop_all` + `lib_cleanup` kini juga untuk `--start`, dilepas (`trap lib_cleanup EXIT`) hanya setelah kunci dipindah ke pid profil a. Jalur `--start` penuh belum dijalankan (gerbang H-1b) |

Sisa tiket "WS-30 lanjutan" dan terkait dari `rincian/WS-60-kewajiban.md` bagian A (kolom pemilik ada di sana), **tidak dikerjakan** dan tidak ditemukan memblokir butir L
(prioritas di papan: "?"): T-03 (batas ukuran baca `read_frame`; WS-10 + WS-30), T-04 (`FocusState.evicted`, `TailscaleView.detail` belum diisi engine; WS-30 lanjutan / WS-40),
T-05 (`Sink::unmapped_usages`; WS-30 lanjutan), T-06 (`AdapterOpts.wayland`; WS-71), T-07 (kait sharing: CloseConnection, setter nama, views origin/relay; WS-31 + konduktor), T-08 (`ClipSync::files_failed`; WS-14),
T-09 (penanda asal tanpa nonce; WS-21 + WS-14 + WS-31), T-10 (normalisasi NFC penuh; WS-31 / WS-80), T-11 (`Unavailable` saat gagal pindah; WS-30), T-12 (ii-iv; WS-40),
T-13 (`files_pick`; WS-50 / WS-31), T-14 (kode `why` tetap; WS-31 + WS-52), T-15 (WS-30, GF-PERF), T-16 (WS-77), T-17 (WS-71), T-18 (WS-31), T-19 (WS-31), T-20 (O-1: nama peer di roster tujuan basi; WS-30 lanjutan), T-21 (O-2: bind `*:47391` tanpa peringatan, alasan galat pairing tak dibedakan; WS-10 / WS-30 lanjutan;
bersinggungan dengan pesan galat L-12 tetapi tes yang membedakan galat manual lulus), T-22 (batas satu sesi pairing masuk per fingerprint, 8 AwaitCommit; WS-30 lanjutan;
bersinggungan dengan L-03 tetapi 8 slot jabat tangan tetap membatasi), T-23 (WS-20 / WS-80), T-24 (WS-80), T-25 (L-17; WS-78 -> WS-80), T-26 (WS-80), T-27 (L-05, dicatat sebagai batas; WS-80), T-28 (WS-30), T-29 (WS-30 -> WS-31), T-30 (WS-77).
Pemilik tiket mengikuti aturan plan "pemilik terakhir berkas itu memperbaikinya": `src/engine/sharing.rs` WS-31, `src/engine/control.rs` WS-30, `connect.js` WS-74 (pemilik G-5, bendera mati bawaan). WS-76 bersyarat (hanya bila WS-75 lanjut; kini BERHENTI sampai H-4) dan lingkupnya hanya drag, jadi tidak menerima tiket ini; tiket yang pemiliknya tidak dijalankan lagi jatuh ke WS-80 (G-6) (Perbaikan 2, review E-1).
Alasan tidak memblokir: tiap tiket menyangkut kinerja, kontrak tambahan, dokumentasi, atau jalur yang tidak diwajibkan sub-butir L yang berstatus lulus; yang menyentuh L-03/L-05/L-10/L-12
sudah tercatat di kolom sisa baris terkait. Papan tidak melabeli prioritas, jadi WS-60 (koordinator perbaikan gelombang 4) mengklasifikasikan semua tiket terbuka
dengan kriteria plan WS-60 sub-tugas 10 (P1: kehilangan/kebocoran input, tuts tersangkut, kebocoran data, kerusakan berkas, pairing tanpa persetujuan; P2: fitur L
tidak berfungsi; P3: lainnya). Hasil: satu-satunya P2 adalah K30-P10 (diperbaiki); tidak ada P1; semua tiket di atas P3. Catatan: T-08 (staging menggantung bila
baca berkas sumber gagal) hanya pada jalur gagal dan tidak mematahkan L-10/L-11 jalur normal; dicatat P3 dengan risiko UX. **Tidak ada tiket P1 atau P2 terbuka.**

## 7. Skrip `scripts/local/*`

Kode keluar bersama: 0 lulus, 1 gagal, 2 prasyarat/argumen, 3 terblokir-manusia (`berizin.sh --grant` selesai = 0). Semua mendukung `--help`.
Semua skrip dengan `--report` menerima berkas opsional; tanpa berkas (atau bila argumen berikutnya diawali `-`) laporan ditulis ke
`target/local-report/<skrip>-<waktu>.txt` dan jalurnya dicetak `laporan=<path>` (Perbaikan 1, review D-2).

| Skrip | Fungsi | Kode keluar |
|---|---|---|
| `lib.sh` | Fungsi bersama (di-source): tmpdir + trap pembersih, kunci GUI, jam monotonik, pairing dua peer headless, penanda `dev-hooks-active.json`, `kv` laporan | tidak dijalankan langsung |
| `_lat.py` | Pembantu analisis log latensi dan rekaman (korelasi, persentil, jendela transfer) | dipakai skrip lain |
| `freeze.sh` | L-07: SIGSTOP pengendali lalu tujuan pada dua headless_peer, ukur pelepasan tuts dan kembali lokal | 0/1/2/3 |
| `latency.sh` | L-14: 10000 event terpacu, p50/p95/p99, hilang/ganda; `--under-load` dengan 1 GiB (bawaan 60000 event sejak WS-80 agar jendela event tumpang tindih dengan transfer), `--burst`, `--release` | 0/1/2/3 (`--soak` = 3) |
| `big-transfer.sh` | L-10: menjalankan tes engine transfer dan `one_gib`, mencetak tabel sub-butir | 0/1/2 |
| `tailscale-local.sh` | L-13: urai `tailscale status --json`, pairing lewat IP tailnet sendiri | 0/1/2/3 (3 = H-5) |
| `pair-restart.sh` | L-03: kepercayaan dan koneksi bertahan setelah restart, plus kasus negatif identitas baru | 0/1/2 |
| `run-pair.sh` | Pasangan bundel desktop `a`/`b` dengan dev-hooks (`--check`, `--start`, `--stop`, `--with-c`, `--fresh`). `--stop` hanya membunuh pid yang lstart-nya sama dengan saat dicatat dan command-nya persis biner bundel/`headless_peer`/`sleep 86400`, dan melepas kunci GUI hanya bila pemiliknya profil `a` yang tercatat. `lstart` dicatat/dibandingkan dengan `LC_ALL=C TZ=UTC0` (tahan locale/zona waktu berbeda); pid tercatat yang hidup tetapi tak cocok memicu peringatan, `result=stop-sebagian` (kode 1), dan kunci GUI dibiarkan. Bila peluncuran gagal sebelum a/b tercatat, trap menghentikan profil lewat `pkill -f` berpola berjangkar `^DEV_HOME/Tetituts.app/Contents/MacOS/tetituts-desktop --profile <nama> `. Env `TETITUTS_NO_DISCOVERY=1` diteruskan ke a/b | 0/1/2/3 (3 = H-1b, belum terbukti penuh) |
| `test-run-pair-ours.sh` | Uji `ours()`/`track()`/`stop_all`/`kill_launched` run-pair (E-3, K-19): proses berargumen jalur repo tidak cocok, pid dipakai ulang tidak cocok, locale/TZ berbeda tetap cocok, pid hidup tak cocok tidak dibunuh dan kunci dibiarkan, `kill_launched` berjangkar. `RUN_PAIR_SRC=<salinan>` menguji mutan | 0/1 |
| `paste-files.sh` | L-11: urutan bukti copy/paste berkas dengan langkah H-3; `--check-prereqs` | 0/1/2/3 |
| `berizin.sh` | Satu perintah butir berizin: cek identitas, bangun + pasang, `--grant`, selftest input/capture/clipboard + run-pair, laporan | 0/1/2/3 (3 = H-1a); hanya `--help`, `sh -n`, dan jalur (a) yang pernah dijalankan |

Status verifikasi skrip: `freeze.sh`, `latency.sh`, `tailscale-local.sh`, `pair-restart.sh` dijalankan nyata; `run-pair.sh --check` dijalankan sampai gerbang H-1b
(kode 3; jalur peluncuran penuh belum terbukti); `big-transfer.sh`, `paste-files.sh` hanya `--list`/`--check-prereqs`; `berizin.sh` hanya jalur (a) (kode 3).

Perbaikan 1 (2026-11-30): perintah persis plan dijalankan lewat `jalankan-aman.sh` dari root worktree:
`sh scripts/local/freeze.sh --report` -> `result=lulus` (a 485,8 ms; b 900,1 ms), laporan `target/local-report/freeze-20261130-215656.txt`;
`sh scripts/local/latency.sh --report` -> kode 0, p50 0,2 / p95 0,7 / p99 1,1 / maks 2,9 ms, 0 hilang/ganda, `result=lulus`;
`sh scripts/local/run-pair.sh --check` -> kode 3 `terblokir-manusia (H-1b)` (bundel ad-hoc dibangun ulang, exe sha256 `eac9d90de29c7108…`), tanpa kunci GUI
atau direktori `tetituts-local.*` tersisa setelah perbaikan trap. Catatan N-7: `pair_peers` memeriksa penanda A sesudah A diluncurkan dengan
`--pair-with/--focus`; dampak nihil karena `headless_peer` hanya ada di build `dev-hooks` dan sinknya `RecordingSink` sintetis.

Perbaikan 2 (2026-11-30): `sh scripts/local/run-pair.sh --check` lewat `jalankan-aman.sh` -> kode 3 `terblokir-manusia (H-1b)`, exe sha256 `7d6d9b49…` (bundel dibangun ulang),
sesudahnya tidak ada `$TMPDIR/tetituts-gui.lock`, 0 direktori `tetituts-local.*`, tidak ada proses `headless_peer`/`tetituts-desktop`/`sleep 86400`, `target/local-dev-state/` kosong.
`sh scripts/local/test-run-pair-ours.sh` (tanpa GUI/build) menguji pola pid `--stop`: kode 0, `result=lulus`.
