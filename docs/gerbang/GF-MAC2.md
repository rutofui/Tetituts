# GF-MAC2: Mac ke Mac, kendali penuh, clipboard, file, sleep, lock, multi-monitor

Status gerbang: belum dijalankan (tidak ada perangkat). Jangan ubah status sel matriks dari bukti lokal.

## Tujuan

Membuktikan di dua Mac nyata (dua mesin terpisah, bukan dua profil di satu Mac) hal yang di satu Mac hanya terbukti sebagian oleh L-04..L-15: kendali dan perpindahan tepi layar, gerak pointer rantai penuh (capture di pengendali, jaringan, injeksi di tujuan), clipboard teks dan file, file/zona drop, Broadcast, sleep, lock, multi-monitor, dan Retina campuran. Kedua peran diuji di kedua Mac (A pengendali ke B tujuan, lalu ditukar), termasuk pelepasan input (chord darurat, watchdog, pelepasan saat putus). Rute: `lan`. Kriteria bersumber dari plan asal bagian 4, 5, 6 (pemulihan input) dan 8.

## Perangkat dan prasyarat

| Butir | Syarat |
|---|---|
| Perangkat | 2 Mac (A dan B), satu LAN/segmen yang sama. Untuk X-MAC-MULTIMON: satu Mac dengan layar kedua. Untuk Retina campuran: satu layar Retina + satu layar non-Retina atau skala berbeda (mode skala layar boleh diubah di Pengaturan Sistem). Broadcast ke subset (GF-MAC2.10) WAJIB perangkat ketiga C (OS apa pun, build dikenal baik); tanpa C langkah itu `belum dikerjakan` dan sel `macos/controller/broadcast/lan` tidak naik. Banyak tujuan dan alur B → C lewat hub diuji di GF-LAN.9 (`X-MULTI-3`). |
| OS | Versi macOS tiap Mac dicatat (plan menargetkan macOS 27 pada Mac pengembangan; Mac lain boleh lebih lama sepanjang >= 11.0, `LSMinimumSystemVersion`). |
| Akun | Sesi desktop pengguna yang sudah masuk dan terbuka (fitur kendali tidak diuji lewat SSH/layar login). |
| Sesi kedua | Siapkan SSH atau terminal lain ke tiap Mac SEBELUM uji capture, untuk `kill`/`kill -CONT` bila input terkunci (R-2). |
| H-1a | Di tiap Mac: `sh desktop/packaging/create-dev-identity.sh` (identitas "Tetituts Local Dev" bersifat per mesin). Boleh dilewati hanya bila build distribusi bertanda tangan (GF-DIST) yang dipakai. |
| H-1b | Di tiap Mac: pasang bundel lewat `install-dev.sh`, beri izin Accessibility, Input Monitoring, dan Jaringan Lokal (juga akses pasteboard bila macOS memintanya) kepada `local.tetituts.desktop`; setujui dialog Keychain. Tanpa ini langkah terkait `terblokir-manusia (H-1b)`, bukan gagal dan bukan lulus. |
| Build | Build biasa (TANPA `dev-hooks`) di kedua Mac: itulah yang diuji. Build `dev-hooks` hanya dipakai pada pra-cek uji-diri di Langkah 0. |
| Git | Catat hash commit yang dibangun (`git rev-parse HEAD`) di lembar hasil. |

## Langkah 0: bangun dan luncurkan

Lakukan di KEDUA Mac, di root repo.

1. Bangun aplikasi desktop (tanpa `dev-hooks`):
   ```sh
   cargo build --locked --release --manifest-path desktop/Cargo.toml
   ```
2. Bungkus, tanda tangani, dan pasang dalam satu perintah (skrip WS-03; untuk masukan berupa biner, `install-dev.sh` memanggil `build-macos-app.sh` dengan `--identity` yang sama; untuk masukan `.app`, `--identity` diabaikan):
   ```sh
   sh desktop/packaging/install-dev.sh desktop/target/release/tetituts-desktop --identity "Tetituts Local Dev" --replace
   ```
   (Jalur `cargo tauri build` milik WS-77 untuk distribusi bukan jalur gerbang ini; bila dipakai, catat dan verifikasi tanda tangannya.)
3. Peluncuran selalu lewat LaunchServices, bukan menjalankan biner di dalam bundel dari terminal (izin akan salah atribusi):
   ```sh
   sh desktop/packaging/run-profile.sh gf 47100
   ```
   (`<profil>` = `gf`, `<port>` bebas 1..65535; di Mac B pakai port yang sama atau berbeda, dicatat.)
4. Pastikan adaptor NATIVE yang terpilih, bukan adaptor nol atau tiruan:
   - a. Build ini tidak berisi kait uji: di direktori profil `gf` TIDAK ada berkas `dev-hooks-active.json` (hanya ditulis build `dev-hooks`), dan tidak ada variabel `TETITUTS_*` dalam peluncuran. Bila berkas itu ada, build salah: hentikan, bangun ulang tanpa `dev-hooks`.
   - b. Pra-cek adaptor nyata lewat uji-diri macOS (HANYA di build `dev-hooks`; pasang build itu sementara, lalu kembalikan build biasa dan ulangi butir 2-3):
     ```sh
     cargo build --locked --manifest-path platform/macos/Cargo.toml --features dev-hooks --bin tetituts-selftest
     sh desktop/packaging/install-dev.sh platform/macos/target/debug/tetituts-selftest --identity "Tetituts Local Dev" --replace
     sh desktop/packaging/selftest.sh input TETITUTS_REQUIRE_TCC=1
     sh desktop/packaging/selftest.sh capture TETITUTS_REQUIRE_TCC=1 TETITUTS_CAPTURE_MAX_SECS=20
     sh desktop/packaging/selftest.sh clipboard TETITUTS_REQUIRE_TCC=1
     ```
     Syarat: kode keluar 0 ketiganya (kode 4 = ada aksi dilewati = tidak konklusif, bukan lulus; kode 2/3 = prasyarat/laporan gagal). Simpan laporan `--report`.
   - c. Di aplikasi build biasa, setelah pairing (GF-MAC2.1), lihat kemampuan yang dilaporkan kedua sisi (label dukungan di UI, bersumber dari `Hello.caps`): minimal `CONTROL_SOURCE`, `CONTROL_TARGET`, `POINTER_ABSOLUTE`, `CLIP_TEXT`, `CLIP_FILES`, `FILE_RECEIVE`, `FILE_SEND`, `BROADCAST_TARGET`. Kemampuan kosong = komponen nol (kerangka) terpilih = Langkah 0 gagal. Penampil kemampuan per peer di UI: menunggu WS-40 (`runtime.rs`, `EngineConfig.support`) dan WS-53 (label dukungan); sampai ada, bukti = log diagnostik yang dikeluarkan WS-40 untuk adaptor terpilih (nama berkas/jalur: menunggu WS-40).
   - d. Izin terbaca benar: panel izin onboarding (WS-50) menunjukkan Accessibility dan Input Monitoring `granted` di kedua Mac.

## Langkah uji

Notasi: A -> B = A pengendali, B tujuan. Ulangi blok bertanda (kedua arah) dengan peran ditukar (B -> A). Catat versi macOS, resolusi dan skala layar tiap Mac.

- **GF-MAC2.1 Pairing dan izin.** Pairing kode 6 digit dari UI di kedua Mac (kode sama di kedua layar, konfirmasi di kedua sisi). Aktifkan izin kendali, Broadcast, clipboard, file per arah. Hasil: kedua Mac saling online; izin per arah tampil; indikator "Dikendalikan oleh ..." saat kendali aktif.
- **GF-MAC2.2 Kendali dasar (kedua arah).** Susun tata letak A kiri/B kanan, Terapkan. Lintasi tepi, ketik 200 karakter acak huruf/angka/simbol ke TextEdit di tujuan, klik, klik ganda, klik tiga kali, klik kanan, tombol tambahan (bila ada), scroll vertikal dan horizontal (arah benar, satuan wajar), seret-seleksi teks. Hasil: setiap tuts diterima tepat satu kali; tidak ada tuts hilang/ganda; tidak ada input yang bocor ke aplikasi lokal pengendali selama kendali.
- **GF-MAC2.3 Tepi layar dan tata letak.** Tepi sejajar sebagian (ukuran layar berbeda): kursor hanya melintas pada segmen aktif yang ditampilkan editor; sudut yang bersentuhan; susunan vertikal; layar dengan skala berbeda. Hasil: posisi saat melintas konsisten secara logis (relatif pada tepi); tata letak pulih setelah aplikasi dibuka ulang di kedua sisi; Batal membuang perubahan.
- **GF-MAC2.4 Gerak pointer rantai penuh.** Ini bagian yang tidak terbukti di satu Mac. Pengendali menggerakkan mouse FISIK (bukan skrip) melintasi tepi dan di dalam layar tujuan. Ukur: (a) posisi `MoveTo` absolut di empat sudut dan tengah layar tujuan, dibaca dengan tangkapan layar berpenanda piksel atau alat baca posisi kursor yang dicatat penguji (selisih dari target); (b) gerak halus saat menyeret cepat dan lambat tidak melompat, tidak ada kursor "hantu" di pengendali (R-8); (c) kursor lokal pengendali tersembunyi/dibekukan dan pulih saat kembali; (d) skala kecepatan/akselerasi dibandingkan (R-10), dicatat subjektif + keluhan.
- **GF-MAC2.5 Pemindahan fokus dan tahan.** Tahan satu huruf (atau tombol mouse), lintasi tepi: perpindahan ditunda sampai dilepas; aplikasi lokal menerima pasangan tekan/lepas utuh; tidak ada tuts tersangkut di salah satu sisi. Kembalikan fokus ke pengendali dengan **Kembali ke komputer ini** dan lewat tepi.
- **GF-MAC2.6 Pelepasan input (kedua arah).** (a) Chord darurat bawaan (Ctrl+Option+Shift+Escape) saat kendali aktif dan Ctrl + tombol mouse ditahan: kendali kembali ke pengendali, semua tuts/tombol milik sesi dilepas di tujuan, ukur waktu. (b) **Ambil alih** di tujuan: lease berakhir, pengendali berhenti mengirim dan input lokal kembali. (c) Matikan proses pengendali (`kill -9`) saat Ctrl dan tombol mouse ditahan: tujuan melepas semuanya dan menolak input lama; ukur dari pembunuhan proses sampai pelepasan terlihat (tuts ditekan lagi di aplikasi uji, tidak ada yang tersangkut). (d) Putuskan jaringan Wi-Fi pengendali tanpa menutup aplikasi (matikan Wi-Fi): sama. (e) Watchdog capture: sesuai nilai bawaan produk (D-20; `TETITUTS_CAPTURE_MAX_SECS` hanya ada di build `dev-hooks`, jangan dipakai di sini); bila hanya terukur di build `dev-hooks`, catat "tidak diukur pada build biasa". (f) Cabut izin Accessibility/Input Monitoring saat capture berjalan: `Stopped(PermissionLost)`, pelepasan, UI menampilkan sebabnya. (g) Secure Input aktif (fokus di kolom kata sandi, mis. dialog Keychain) di pengendali: mode tahan ditolak/`ForceLocal(SecureInput)` tanpa mengunci, pulih otomatis saat Secure Input selesai.
- **GF-MAC2.7 Clipboard teks (kedua arah).** Teks Unicode (aksara Latin beraksen, CJK, emoji, 1 MiB), salin cepat berturut-turut, salin di tengah kendali. Hasil: isi sama persis; tidak memantul A -> B -> A; isi yang ditandai rahasia/sementara (pengelola kata sandi) tidak diumumkan; log tidak memuat isi.
- **GF-MAC2.8 Clipboard file (kedua arah).** Salin berkas (multi-file, folder bertingkat, file kosong, nama Unicode, nama bentrok) di Finder A. Hasil: status "Menyiapkan file. Clipboard lokal masih aktif" lalu "Siap ditempel"; tempel sebelum "Siap" tetap memberi isi lama; setelah "Siap" URL di pasteboard B menunjuk cache B (bukan berkas sumber di A); tempel di Finder ke folder kosong menghasilkan berkas identik (SHA-256 sumber = tujuan, `shasum -a 256`); salin baru di tengah transfer membatalkan penyiapan; pencabutan izin membatalkan dan membersihkan.
- **GF-MAC2.9 File transfer dan zona drop (kedua arah).** Jatuhkan berkas ke panel tujuan di aplikasi (zona drop) dengan folder penerimaan terpilih; multi-file, folder bertingkat, file kosong, nama Unicode, konflik nama (ganti nama, lewati), batal, disk hampir penuh bila dapat disimulasikan (volume kecil), sumber berubah di tengah. File 1 GiB lewat IP: hash sama; catat waktu dan laju. Hasil: berkas hanya muncul di folder yang dituju; sumber utuh.
- **GF-MAC2.10 Broadcast ke subset (kedua arah, butuh C).** Mac pengendali punya dua tujuan: Mac lainnya dan C. (a) Broadcast ke {Mac lainnya} saja, ketik 100 karakter acak ke editor di semua tujuan: Mac tujuan menerima 100 karakter tepat sekali, C menerima 0. (b) Broadcast ke {Mac lainnya, C}: keduanya menerima 100 karakter identik. (c) Hentikan Broadcast: input kembali ke perilaku fokus biasa; tidak ada tuts tersangkut di tujuan mana pun (penampil input mentah). Tanpa C: `belum dikerjakan`.
- **GF-MAC2.11 Sleep.** (a) Tidurkan tujuan B saat lease aktif dan Ctrl ditahan; bangunkan: tuts dilepas, pengendali kembali lokal, sesi pulih atau perlu dipilih ulang (catat), tidak ada input lama diterapkan, izin tetap. (b) Tidurkan pengendali A saat kendali aktif; bangunkan: pengendali kembali lokal, tidak ada tuts tersangkut di B. (c) Tidur saat transfer file berjalan: transfer gagal bersih atau resume sesuai desain; tidak ada berkas parsial yang terbit.
- **GF-MAC2.12 Lock.** (a) Kunci layar B (Ctrl+Cmd+Q) saat kendali aktif: tuts dilepas, tidak ada input diterapkan ke layar kunci, `Locked` lalu `Unlocked` tercatat, sesi pulih sesuai desain. (b) Kunci layar A saat kendali aktif: pengendali kembali lokal. (Alur B -> C lewat hub dan banyak tujuan: GF-LAN.9, `X-MULTI-3`; Broadcast ke subset: GF-MAC2.10.)
- **GF-MAC2.13 Multi-monitor (X-MAC-MULTIMON).** Mac dengan dua layar sebagai tujuan, lalu sebagai pengendali: Identifikasi menyorot layar yang benar; urutan layar sama dengan Pengaturan Sistem; seret layar di editor; kursor melintas hanya pada segmen aktif; cabut kabel layar kedua lalu sambungkan lagi: posisi tersimpan dan jalur hanya aktif saat tersedia, tanpa crash; layar cermin diperlakukan sebagai satu.
- **GF-MAC2.14 Retina campuran (X-MAC-MULTIMON).** Satu Mac dengan layar Retina + non-Retina (atau skala berbeda, mis. "Lebih banyak ruang"): kursor melintas antar-layar lurus secara logis; `MoveTo` di sudut layar berskala berbeda tepat; tata letak dalam titik logis cocok dengan Pengaturan Sistem; ubah skala layar saat terhubung: layout diperbarui, tanpa kursor terjebak.
- **GF-MAC2.15 Finder dan pemulihan setelah izin.** Tempel dan drop di Finder (bagian 4 plan asal: "Uji Finder"); tolak lalu berikan kembali izin: aplikasi pulih tanpa restart atau memberi tahu tegas bila perlu restart.

## Nilai yang dicatat

| Nilai | Satuan/format | Langkah |
|---|---|---|
| Hash commit build, hasil `selftest.sh` (3 mode) | teks, kode keluar | 0 |
| Versi macOS, model, layar (resolusi, skala) tiap Mac | teks | semua |
| Tuts hilang/ganda dari 200 karakter | bilangan | 2 |
| Selisih posisi absolut 4 sudut + tengah | piksel | 4 |
| Waktu pelepasan dan kembali lokal: chord darurat, Ambil alih, `kill -9`, Wi-Fi mati, cabut izin, sleep, lock; angka mentah dan + 200 ms | ms, menurut AP ([README.md](README.md), "Aturan ukur pelepasan"): rekaman dengan jam tampil + penampil input mentah di tujuan | 6, 11, 12 |
| Karakter diterima per tujuan saat Broadcast (a)/(b) | bilangan | 10 |
| Input lama diterapkan setelah lease berakhir | bilangan (target 0) | 6, 11, 12 |
| Hash SHA-256 sumber vs tujuan, ukuran, waktu, laju (1 GiB) | hex, MiB/s | 8, 9 |
| Status clipboard sebelum/sesudah "Siap ditempel", URL pasteboard | teks | 8 |
| Kemampuan yang dilaporkan peer (`Hello.caps`) | daftar | 0 |
| Perilaku multi-monitor/Retina (urutan layar, segmen aktif, skala) | teks + tangkapan layar | 13, 14 |
| Kesan latensi/kecepatan pointer (bukan angka resmi; angka p95 di GF-PERF) | teks | 4 |

## Kriteria lulus

Semua syarat berikut, pada kedua arah, kecuali dinyatakan lain:
- Langkah 0 terpenuhi (build tanpa kait, adaptor native terpilih, uji-diri keluar 0 atau dicatat `terblokir-manusia (H-1b)` dengan sebabnya).
- GF-MAC2.1: pairing berhasil dengan kode yang sama di kedua layar dan konfirmasi di kedua sisi; izin per arah tampil dan berlaku (fitur yang izinnya mati ditolak; dicoba sekali per izin); indikator "Dikendalikan oleh ..." tampil selama kendali aktif dan hilang ≤ 2 detik setelah kendali berakhir.
- GF-MAC2.2: 0 tuts hilang/ganda; 0 kebocoran input ke aplikasi lokal pengendali.
- GF-MAC2.3: pada 10 lintasan per susunan (sejajar sebagian, sudut, vertikal, skala berbeda), kursor melintas hanya pada segmen aktif (0 lintasan di luar segmen) dan masuk pada posisi relatif yang sama ± 1 % panjang tepi; tata letak identik setelah aplikasi dibuka ulang di kedua sisi; Batal mengembalikan tata letak tersimpan (0 perubahan tersisa).
- GF-MAC2.4: selisih posisi absolut <= 1 px di empat sudut dan tengah (kriteria L-04 diulang pada rantai penuh); kursor tidak melompat.
- GF-MAC2.5: nol tuts tersangkut; pasangan tekan/lepas utuh.
- GF-MAC2.6/11/12: pada tiap percobaan, semua tuts/tombol milik sesi dilepas di tujuan dan pengendali kembali lokal dengan waktu terukur + 200 ms ≤ 2 detik menurut AP (acuan = aksi pemicu; [README.md](README.md), "Aturan ukur pelepasan"; target awal plan asal bagian 8); 0 input lama diterapkan setelah ID lease dinonaktifkan; chord darurat dan Ambil alih bekerja; (f) dan (g) tidak mengunci input lokal dan UI menyebut sebabnya.
- GF-MAC2.7/8/9: hash sumber = tujuan; tidak ada pantulan; berkas hanya di folder yang dituju; sumber utuh; tidak ada isi/nama berkas pribadi di log.
- GF-MAC2.10: (a) Mac tujuan 100/100 karakter, C 0 karakter; (b) kedua tujuan 100/100 karakter identik; (c) 0 tuts tersangkut; kedua arah (tiap Mac sebagai pengendali).
- GF-MAC2.13/14: Identifikasi menyorot layar yang benar pada 100 % layar; urutan layar sama dengan Pengaturan Sistem; `MoveTo` di sudut tiap layar (termasuk layar berskala berbeda) selisih <= 1 px; 0 lintasan di luar segmen aktif; 0 crash dan 0 kursor terjebak saat layar dicabut/disambung atau skala diubah; posisi tersimpan pulih setelah layar disambung lagi.
- GF-MAC2.15: tempel dan drop di Finder menghasilkan berkas dengan hash identik; setelah izin ditolak lalu diberikan kembali, fitur kembali bekerja tanpa restart, ATAU aplikasi menampilkan pesan tegas "perlu mulai ulang" dan fitur bekerja setelah dimulai ulang (0 kegagalan diam-diam).
- Tes yang melewati dirinya (mis. `cargo test`, uji-diri tunggal) bukan bukti gerbang; hanya hasil di dua Mac nyata yang dihitung. Langkah yang tidak dapat dijalankan (perangkat ketiga, layar kedua) dicatat `belum dikerjakan` dan sel/butir terkait tidak ditutup.

## Sel matriks yang ditutup

Rujuk `docs/matriks-kemampuan.md` (Aturan 3). Sel tertutup hanya bila semua langkah yang tercantum untuk sel itu `lulus` di gerbang fungsi (GF-MAC2, yang berjalan di rute `lan`) DAN gerbang rute GF-LAN lulus dengan sekurangnya satu Mac sebagai Perangkat 1 atau 2 di GF-LAN.1-.5 (peserta, matriks Aturan 3b; GF-LAN.9 saja tidak dihitung). Fitur tidak perlu diulang di GF-LAN. Batas tercatat tidak menaikkan sel.

| Sel grid | Ditutup oleh langkah |
|---|---|
| `macos/controller/capture/lan` | GF-MAC2.1, .2, .3, .4, .5, .6 |
| `macos/target/inject/lan` | GF-MAC2.1, .2, .3, .4, .6 |
| `macos/both/clipboard_text/lan` | GF-MAC2.7 |
| `macos/both/clipboard_files/lan` | GF-MAC2.8, .15 |
| `macos/both/file_transfer/lan` | GF-MAC2.9, .15 |
| `macos/both/drop_zone/lan` | GF-MAC2.9 |
| `macos/controller/broadcast/lan` | GF-MAC2.10 (wajib perangkat ketiga; tanpa itu sel tidak naik) |
| `macos/both/drag_native/lan` | TIDAK di sini; ditutup GF-DRAG (per arah) |

Butir Tabel B: `X-MAC-MULTIMON` (GF-MAC2.13, .14), `X-SLEEPLOCK-macos` (GF-MAC2.11, .12). Sel `macos/*/*/tailscale` dan `macos/*/*/ble` ditutup GF-TS dan GF-BLE yang mengulang subset fitur dengan Mac sebagai peserta.

## Bila gagal

Catat langkah, kedua OS+versi, hash build, log aplikasi (tanpa isi clipboard/ketikan/nama berkas pribadi), rekaman layar, dan apakah input tersangkut. Butir gerbang menjadi `gagal`; Status gerbang sel matriks terkait tetap `menunggu-gerbang` dengan kolom Bukti berisi "GF gagal <tanggal>, lembar hasil" (tanpa klaim sebagian). Kegagalan P1 (input bocor atau tersangkut, data bocor, berkas rusak, pairing tanpa persetujuan) menjadi tiket prioritas tertinggi ke pemilik berkas; ulangi blok langkah terkait setelah perbaikan, bukan seluruh gerbang kecuali perbaikan menyentuh jalur input.

## Lembar hasil

```
GF-MAC2 hasil
Tanggal:                 Penguji:
Commit (git rev-parse HEAD):
Mac A: model / macOS / layar (res, skala):
Mac B: model / macOS / layar (res, skala):
Perangkat ketiga C (wajib untuk .10): OS / build
Rute: lan   Jaringan (Wi-Fi/kabel):
Langkah 0:  build tanpa dev-hooks [ ]  dev-hooks-active.json tidak ada [ ]  selftest input/capture/clipboard keluar 0 [ ] (laporan: )  caps peer terisi [ ]
Hasil per langkah (lulus | gagal | terblokir-manusia (H-n) | belum dikerjakan), A->B / B->A:
 .1  .2  .3  .4  .5  .6(a-g)  .7  .8  .9  .10  .11  .12  .13  .14  .15
Nilai (lihat tabel "Nilai yang dicatat"):
Bukti/log (jalur berkas, rekaman):
Butir Tabel B: X-MAC-MULTIMON = ___   X-SLEEPLOCK-macos = ___
Sel grid: tiap sel pada tabel di atas = lulus-gerbang | menunggu-gerbang (lulus-gerbang hanya bila GF-LAN juga lulus dengan Mac sebagai Perangkat 1 atau 2 di GF-LAN.1-.5; batas tercatat ditulis di Bukti)
Waktu pelepasan per percobaan (AP; mentah / +200 ms):
Catatan/batas:
```
