# Hasil implementasi Tetituts

12 Desember 2026 · [Audit awal](README.md) · [Kriteria penerimaan](PLAN.md) · [Kontrak engine dan IPC](../kontrak/perubahan-g0b.md#desktop-status-and-recovery-changes-2026-12-12)

Keempat belas temuan sudah ditangani dalam perubahan lokal di atas `2792e67`. Format pesan jaringan dan profil tersimpan tetap sama. Pengujian dilakukan pada macOS arm64 dengan data sintetis, tanpa memasang aplikasi ke profil harian. Dukungan perangkat fisik masih mengikuti bukti pada matriks dukungan.

## Perubahan yang dapat diperiksa

| Temuan | Perilaku baru | Bukti utama |
|---|---|---|
| 01 · Kunci dan tidur | Kendali biasa, Broadcast dan shared pointer menunggu sampai kedua kondisi bebas. Aktivasi tepi Wayland saat diblokir langsung dilepas. | [Pengujian dua urutan](../../tests/engine_broadcast.rs), [shared pointer](../../tests/engine_shared.rs), [aktivasi tepi](../../src/engine/control.rs) |
| 02 · Persetujuan | Setelah konfirmasi, izin dan peran dikunci sesuai salinan yang dikirim. Close menutup dialog selama menunggu. Galat mengembalikan akses edit. | [Tes Devices](../../desktop/ui-tests/devices.test.mjs), aksi WebView `pairing-confirm-permissions` |
| 03 · Nama sama | Komputer bernama sama dibedakan dengan ID yang dapat dicocokkan di Devices. Pemilihan mengikuti ID ketika urutan atau jalur berubah. Pengiriman ditahan bila tujuan hilang. | [Identitas lintas panel](../../desktop/ui-tests/identity.test.mjs) |
| 04 · Konflik campuran | Desktop dan penyimpanan menggunakan validator nama yang sama. Konflik tanpa keputusan sah tetap di area sementara saat nama lama sudah bebas. | [Penyimpanan Unix dan Windows](../../src/transfer_storage.rs), [tes dua konflik](../../src/transfer_mgr.rs) |
| 05 · Edit nama | Mengetik setelah Rename atau Skip membatalkan keputusan lama. Enter mengonfirmasi nama terbaru. Pembaruan progres menjaga fokus dan seleksi. | [Tes Files](../../desktop/ui-tests/transfer.test.mjs), aksi WebView `transfer-edit-rename` |
| 06 · Hasil parsial | Files menampilkan hasil per entri dan akses ke file lokal yang tersimpan. Pembatalan dan kedaluwarsa memiliki penjelasan berbeda. Konflik memakai satu tenggat 300 detik dari konflik pertama. | [Tes hasil dan tenggat IPC](../../tests/ipc_snapshot.rs), [pengujian isi folder](../../tests/engine_sharing.rs) |
| 07 · Clipboard | Antrean penuh langsung gagal. Setelah 60 detik tanpa jawaban, hasil menjadi `unconfirmed` tanpa kirim ulang. Balasan lama tidak mengganti status pada sesi baru atau pembacaan baru yang gagal. | [Tes transport clipboard](../../src/engine/sharing/clip.rs) |
| 08 · Broadcast | Upaya tanpa anggota berakhir eksplisit. Anggota yang menerima tetap aktif. Balasan terlambat tidak mengeluarkan komputer yang dipilih ulang. | [Pengujian controller](../../src/engine/control.rs), [integrasi Broadcast](../../tests/engine_broadcast.rs) |
| 09 · Pembaruan | Engine memeriksa kesiapan sebelum mengunduh dan saat memasang. Pemegang dan pengikut pointer mendapat petunjuk untuk menonaktifkan berbagi. | [Tes pemeriksaan pemasangan](../../desktop/src/cmd_update.rs), [penjelasan di Settings](../../desktop/ui-tests/settings.test.mjs) |
| 10 · Pelepasan input | Saat pelepasan gagal, kendali baru dan restart diblokir. Adapter mencoba ulang tiga kali setiap 100 ms lalu memulai ulang capture. Kendali dibuka setelah konfirmasi atau penghentian lengkap. | [Pemulihan sumber input](../../src/engine/control.rs) |
| 11 · Status | Layout membatasi klaim penyimpanan ke komputer ini. Files memisahkan antrean, persiapan dan waktu menunggu penerima. | [Layout](../../desktop/ui-tests/layout.test.mjs), [antrean dan penawaran](../../src/engine/sharing/xfer.rs) |
| 12 · Pintasan | Connect by address langsung memfokuskan alamat. Manage permissions menuju izin file perangkat yang dimaksud dan menjelaskan bila perangkat menghilang. | [Tes identitas dan fokus](../../desktop/ui-tests/identity.test.mjs), aksi WebView `same-name-permission-and-address-shortcuts` |
| 13 · Ketersediaan | Build tanpa BLE menyembunyikan permintaan izin Bluetooth. Wayland memerlukan Linux dan backend yang tersedia. Menyimpan pengaturan lain mempertahankan preferensi lama. | [Keputusan build](../../desktop/src/cmd_state.rs), [izin OS](../../desktop/ui-tests/onboarding.test.mjs) |
| 14 · Tampilan sempit | Pemilih panel dan jumlah tindakan tertunda menggantikan menu panjang saat ruang terbatas. Notifikasi tidak menutupi tombol yang difokuskan. View transfer menuju tawaran atau konflik terkait. | [Tes navigasi](../../desktop/ui-tests/shell.test.mjs), [matriks WebKit](../../desktop/ui-tests/webkit.swift) |

Saat pertama digunakan, Devices menawarkan dua jalur pairing. Detail alamat dapat dibuka jika perlu. Saat sesi aktif, ringkasan di navigasi menunjukkan lokasi pointer atau pihak yang mengendalikan serta cara kembali. Files mendahulukan tindakan berdasarkan sisa waktu. Aplikasi juga memberi notifikasi konflik saat jendela tidak aktif tanpa menampilkan nama atau lokasi file.

Batas konfirmasi teks 60 detik merupakan keputusan implementasi. Setelah verifikasi file, pengirim menunggu hingga 600 detik untuk memberi ruang bagi penyimpanan awal dan akhir masing-masing 120 detik, keputusan 300 detik dan jeda 60 detik. Mencoba nama lain tidak memperpanjang tenggat keputusan penerima.

## Verifikasi lokal

[Ringkasan keluaran pengujian](evidence/implemented-checks.txt) memisahkan putaran awal, pengujian ulang, dan pemeriksaan tambahan.

| Pemeriksaan | Hasil |
|---|---|
| Inti Rust | 1.140 lulus pada putaran seluruh target, satu tes 1 GiB dipisahkan. Setelah dua regresi tambahan, 966 tes pustaka lulus, termasuk dua kasus baru. Tes kontrol, Broadcast, shared pointer dan IPC juga diulang dan lulus. Total 1.142 kasus inti standar yang berbeda. |
| Transfer 1 GiB | [Tes terpisah](../../tests/engine_sharing.rs#L1704) lulus. Ukuran dan SHA-256 cocok serta staging bersih. Endpoint berjalan lokal dengan data buatan. |
| Desktop Tauri | 137 lulus pada konfigurasi biasa. Uji fitur BLE juga lulus dengan fitur dikompilasi. Verifikasi updater terpisah lulus memakai paket macOS tanpa payload dan kunci QA sementara. Uji mencakup versi salah, byte yang diubah dan kesesuaian hash. Tidak ada instalasi. |
| Adapter macOS | 184 lulus pada putaran biasa. Dua tes opsional untuk enumerasi monitor dan aktivitas daya lulus. Satu tes opsional untuk visibilitas kursor gagal pada putaran awal dan [lulus setelah perbaikan](#perbaikan-kursor-macos). |
| UI dan pengemasan | 457 tes Node, 30 aksi Tauri, 8 kombinasi WebKit, 2 tes kebijakan push, 4 tes gerbang rilis dan 7 tes pengolah latensi lulus. |
| Format dan lint | Format Rust dan pemeriksaan diff lulus. Clippy seluruh target inti dan desktop lulus dengan peringatan sebagai galat. Clippy adapter macOS lulus. Kompilasi inti tanpa fitur jaringan masih menghasilkan sembilan peringatan kode tidak terpakai yang tercatat saat audit. |
| Pemeriksaan lintas target | Inti Windows x64 termasuk target tes lolos pemeriksaan kompilasi menggunakan Clang dan header sementara. Adapter Windows juga lolos. Inti Linux x64 diperiksa tanpa fitur bawaan. Belum ada eksekusi native Windows atau Linux. |

**Hasil awal Rust sebelum perbaikan kursor adalah 1.467 lulus dan satu gagal.** Jumlah ini menghitung setiap kasus satu kali, termasuk tes 1 GiB serta verifikasi tanda tangan sementara. Pengulangan lintas fitur tidak ditambahkan.

[Hasil 30 aksi Tauri](evidence/implemented-webview.json) mencakup pembesaran, fokus tawaran, nama tujuan, izin pairing dan penyuntingan konflik. Seluruh aksi lulus tanpa galat konsol. [Tampilan awal pada 100%](evidence/implemented-first-run.png) dan [pemilih panel pada 200%](evidence/implemented-zoom.png) memakai data uji. Pemeriksaan WebKit memuat halaman aplikasi asli di luar layar pada 520 × 560 dan 1140 × 800, tema terang dan gelap, pembesaran 100% dan 200%. Delapan kombinasi lulus pemeriksaan pembukaan tujuh panel, ruang isi, lebar dan posisi fokus.

[CI macOS](../../.github/workflows/ci.yml) kini menjalankan uji mandiri dengan IPC tiruan, memeriksa setiap aksi dan galat konsol, serta mengunggah laporan dan tangkapan layar sintetis bila gagal. Pemeriksaan lokal tidak menjalankan GitHub Actions di server.

Perintah untuk mengulang pemeriksaan utama dari akar repo, dengan keluaran WebView di direktori sementara yang sudah disiapkan.

```sh
rtk cargo test --locked --all-targets -- --test-threads=1
rtk cargo test --locked --test engine_sharing -- one_gib_transfer_hash_matches_source --exact --ignored --test-threads=1
rtk cargo test --locked --manifest-path desktop/Cargo.toml -- --test-threads=1
rtk cargo test --locked --manifest-path platform/macos/Cargo.toml -- --test-threads=1
rtk cargo clippy --locked --all-targets -- -D warnings
rtk cargo clippy --locked --manifest-path desktop/Cargo.toml --all-targets -- -D warnings
rtk node --test --test-concurrency=1 desktop/ui-tests/*.test.mjs
rtk cargo run --locked --manifest-path desktop/Cargo.toml --features dev-hooks -- --self-test ui --report "$TMPDIR/tetituts-ui.json"
rtk python3 desktop/ui-tests/check-webview.py "$TMPDIR/tetituts-ui.json"
rtk swift desktop/ui-tests/webkit.swift "$TMPDIR/tetituts-webkit"
```

## Perbaikan kursor macOS

Pada macOS 27.3 dengan dua monitor, tes awal pernah gagal walau CoreGraphics menerima permintaan sembunyi. Saat diulang sebelum perubahan, tes yang sama lulus. Pemicu kejadian awal belum dipastikan. [Tes regresi baru](../../platform/macos/src/cursor.rs#L589) mereproduksi kegagalan dengan menonaktifkan properti latar pada koneksi WindowServer proses uji setelah pemakaian pertama. Versi yang menyimpan hasil pengaturan sekali per proses gagal dalam kondisi ini.

[Penjaga kursor](../../platform/macos/src/cursor.rs#L155) kini memasang kembali properti pada setiap permintaan sembunyi. Pengaturan ini tetap bergantung pada simbol privat macOS. Pemeriksaan pertama menunggu 40 ms tanpa menghentikan pemrosesan input. Bila diperlukan, aplikasi mencoba ulang maksimal tiga kali. Setiap permintaan sembunyi yang berhasil harus diimbangi dengan permintaan tampil sebelum mencoba lagi. [Capture](../../platform/macos/src/capture.rs#L1334) tetap dapat menyembunyikan kursor saat pemisahan gerak mouse ditolak dan posisi ditahan dengan mengembalikan kursor ke titik semula.

Sesudah perbaikan, **379 tes lulus** dalam pemeriksaan terarah. Jumlah ini mencakup 214 tes adaptor macOS dengan seluruh fitur, dua tes kursor nyata yang dijalankan terpisah, 137 tes desktop, dan 26 tes integrasi shared pointer. Format dan Clippy adaptor lulus. Dua tes opsional monitor dan daya serta tes paket updater tidak diulang dalam pemeriksaan ini.

Pemeriksaan terpisah memakai ScreenCaptureKit untuk membandingkan area 64 × 64 titik di sekitar kursor dengan latar tanpa kursor. Pada dua pengukuran, jumlah piksel berbeda sebelum, saat tersembunyi, dan setelah pulih adalah 873 → 0 → 873 dan 1.339 → 0 → 1.339. Gambar awal dan akhir identik dalam setiap pengukuran. Status CoreGraphics juga berubah dari terlihat menjadi tersembunyi lalu terlihat lagi. Perbandingan dilakukan dalam memori tanpa menyimpan gambar layar pengguna. Pengujian fisik lintas perangkat [GF-POINTER](../gerbang/GF-POINTER.md) masih tertunda.

Untuk mengulangi dua tes kursor nyata, gunakan sesi macOS aktif dengan layar terbuka dan kursor terlihat. Biarkan mouse diam selama pengujian. Tes menyembunyikan kursor sebentar dan memeriksa pemulihannya.

```sh
rtk cargo test --locked --manifest-path platform/macos/Cargo.toml --lib -- system_background_hide --ignored --test-threads=1
```

## Yang masih perlu dibuktikan

- Jalankan pilot dengan paket dari satu SHA pada MacBook, Mac mini dan HYPE-R Windows memakai profil uji dan dokumen kosong. Catat hash paket, OS, skala layar dan rute aktual per arah untuk LAN lalu Tailscale.
- Ikuti [matriks fisik dan syarat penghentian](PLAN.md#mutu-teknik-dan-validasi) untuk input lintas layar, kunci dan bangun, pelepasan tombol, waktu pulih, latensi saat transfer, konflik nyata pada Windows, serta pemasangan dan pembaruan dengan profil terjaga. Skenario empat komputer memerlukan perangkat tambahan.
- Uji urutan fokus melalui VoiceOver dan Narrator serta tiga tugas pengguna baru. Belum ada data pengguna untuk menilai kecepatan onboarding atau perubahan tingkat salah pilih.
