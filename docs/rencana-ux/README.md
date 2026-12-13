# Rencana implementasi UI dan UX Tetituts

13 Desember 2026 · Acuan desain `92f7291` · Implementasi desktop di atas `d95dc03` · Menunggu uji pengguna dan perangkat

[Mockup gabungan interaktif](mockup-ui-ux.html) · [Usulan UI di MacBook](sumber-macbook/README.md) · [Mockup asli](sumber-macbook/tetituts-mockup.html) · [Spesifikasi desain](DESAIN.md)

**Status implementasi** — Build dari kode ini langsung memakai empat menu dan delapan panel, termasuk [Home](../../desktop/ui/panels/home.js). Peta membaca susunan yang sudah diterapkan. Editor menyimpan draf secara terpisah. [Status sesi](../../desktop/ui/lib/session.js) menentukan penerima input dan tindakan pemulihan. Izin saat pairing, tujuan kiriman, dan jeda clipboard memerlukan konfirmasi yang sesuai. Penyimpanan pengaturan tetap memakai `settings_rev` dan perubahan per kolom. Protokol serta format profil tetap sama.

Lihat [hasil uji dan delapan tangkapan WebKit](VALIDASI.md#pemeriksaan-implementasi). Rencana, estimasi dan temuan versi acuan di bawah ini dipertahankan untuk penelusuran. Rilis ke perangkat pengguna masih menunggu pilot.

**Rekomendasi saya** — Jadikan peta dan status sesi sebagai titik awal pekerjaan sehari-hari. Pertahankan empat menu global. Letakkan *Home* dan *Devices* bersebelahan di *Workspace* agar pengguna bisa berpindah dari gambaran meja ke koneksi dan izin tanpa mencari menu lain. Garis dan label menunjukkan penerima input. Memilih monitor hanya membuka rincian.

**Tujuan utama** — Pengguna baru dapat memindahkan kursor ke komputer yang dimaksud dan membawanya pulang. Pengguna lama dapat langsung bekerja, memahami ke mana ketikan dan salinan teks bisa masuk, serta memulihkan kendali tanpa mencari pengaturan. Orang yang hanya ingin berbagi file dapat melewati konfigurasi mouse dan keyboard.

Mulai dari dua masalah yang bisa diperbaiki dalam antarmuka sekarang. Bedakan tombol untuk mengendalikan komputer lain dan mengambil kembali kendali lokal. Lalu perjelas siapa yang mendapat izin clipboard. Setelah itu, jadikan peta monitor sebagai halaman utama bagi pengguna yang sudah memasangkan komputer.

| Untuk memutuskan | Baca |
|---|---|
| Bagian desain MacBook yang diadopsi, alasan penyesuaian, dan cara mencoba skenario | [Keputusan visual dan panduan prototipe](DESAIN.md) |
| Prioritas, perkiraan upaya, dan syarat rilis | [Paket kerja](#paket-kerja) dan [tahap peluncuran](#tahap-peluncuran) |
| Apa yang terlihat saat pertama kali membuka aplikasi atau ketika sesi terganggu | [Spesifikasi alur, status, dan teks antarmuka](ALUR.md) |
| Cara membuktikan hasil dan menentukan apakah perlu kembali ke versi sebelumnya | [Matriks validasi, uji pengguna, dan uji perangkat](VALIDASI.md) |

## Dasar keputusan

| Temuan pada versi acuan | Dampak yang perlu diuji | Perubahan yang diusulkan |
|---|---|---|
| [Evaluasi UI MacBook](sumber-macbook/README.md) menunjukkan komputer pengendali lebih menonjol dari penerima. [Layout](../../desktop/ui/panels/layout.js) menggunakan peran pengendali untuk penanda. [Panduan merek](../brand/src/guide.py) menempatkan garis pada penerima. | Orang dapat salah mengira ke mana ketikannya akan masuk. | Pisahkan identitas lokal, peran, penerima, pilihan dan fokus keyboard. Uji pengenalan komputer lokal dan penerima setelah paparan dua detik pada U6. |
| [Dua tombol Take control](bukti/dua-arah-kendali.png) dapat muncul bersamaan. [Kartu perangkat](../../desktop/ui/panels/devices.js) dan [navigasi](../../desktop/ui/lib/navigation.js) memanggil perintah berbeda. | Saat kursor tersangkut, tindakan yang mengembalikan kendali sulit dikenali. | Sebut komputer tujuan. Pertahankan satu tindakan pemulihan yang mudah dijangkau dari semua halaman dan tray. |
| Di [skenario tanpa izin tulis](bukti/clipboard-tanpa-izin.png), *Sync enabled* muncul bersama tombol kirim nonaktif. | Pengguna belum tahu apakah teks bisa keluar, kepada siapa, dan izin mana yang kurang. | Pisahkan status fitur, izin per arah, dan hasil kiriman. Buka izin untuk perangkat terkait langsung dari Sharing. |
| Pada [layar awal](../../desktop/ui/panels/devices.js), *Pair with a nearby computer* hanya memindahkan fokus ke judul daftar. Setelah tersambung, *Incoming pairing* tetap berada di atas perangkat yang dipakai. | Tombol terasa tidak bereaksi saat daftar sudah terlihat. Aksi untuk menambah perangkat lebih menonjol daripada tugas harian. | Mulai dari pilihan komputer yang nyata. Setelah terpasang, tampilkan peta, sesi, dan hambatan terdekat. |
| [Dialog pairing](../../desktop/ui/panels/devices.js) memuat enam izin, ditambah pilihan peran pada pemrakarsa. [Tujuh menu utama](../../desktop/ui/index.html) memisahkan informasi yang dibutuhkan untuk menyelesaikan satu tugas. | Orang harus memahami istilah teknis dan berpindah halaman sebelum mencoba kursor. | Kelompokkan izin berdasarkan tujuan, pertahankan konfirmasi eksplisit, dan satukan akses dalam empat menu. |

Dua gambar di atas berasal dari WebKit macOS dengan data sintetis pada revisi acuan. [Cara mereproduksi](VALIDASI.md#kondisi-awal) menjelaskan prasyaratnya. Dampak terhadap manusia masih berupa hipotesis. [Audit 12 Desember](../audit-2026-12-12/IMPLEMENTATION.md) sudah menghasilkan perbaikan penting, termasuk identitas tujuan, pemulihan fokus, konflik file, dan navigasi sempit. Perlakukan hasil tersebut sebagai perilaku yang wajib dipertahankan.

## Struktur produk

| Menu utama | Isi dan aksi utama | Asal fungsi saat ini |
|---|---|---|
| **Workspace** | *Home* berisi peta monitor, status sesi, ringkasan berbagi dan *Arrange displays*. *Devices* berisi perangkat, *Add device*, izin dan penyambungan ulang. | Devices, Layout, penemuan dan pairing dari Connections |
| **Sharing** | Tindakan masuk yang perlu segera dijawab, kirim berkas, clipboard, transfer berjalan dan hasil yang masih tersedia | Files beserta clipboard dan notifikasi |
| **Broadcast** | Pilih tujuan, monitor dan jenis input. Tinjau penerima aktual dan hentikan sesi. | Broadcast |
| **Settings** | This computer, Mouse and keyboard, System permissions, Network, Incoming files, Updates dan Advanced | Settings, System permissions, alamat manual, diagnosis jaringan dan Tailscale dari Connections |

*Home* menjadi tampilan awal setelah ada pasangan. Untuk pengguna baru, *Workspace* menawarkan *Add device* dan jalur menerima pasangan. Pilihan *Devices* tetap tampak saat ruang menyempit. Saat akses dari notifikasi atau pemulihan diperlukan, dahulukan tujuan tersebut.

Alamat manual dapat dibuka juga dari *Add device*. Izin OS dapat dibuka dari langkah yang terhambat. Keduanya menuju tampilan yang sama dengan jalur Settings dan menyediakan cara kembali ke tugas semula. Jumlah tawaran dan konflik yang perlu dijawab tetap terlihat di Sharing. Masalah izin dan pembaruan menuju bagian Settings yang tepat.

**Batas pekerjaan.** Pertahankan tema Clay & Linen, dukungan terang dan gelap, bahasa Inggris pada aplikasi, serta perilaku dasar engine. Prioritas perangkat adalah macOS dan Windows x64. Pertahankan batas kemampuan Linux yang eksperimental. Tidak ada perubahan protokol jaringan, migrasi profil, pengumpulan telemetri, riwayat isi clipboard, penambahan layanan awan, atau aktivasi izin otomatis dalam usulan ini. Peningkatan presisi indikator yang memerlukan data baru dibahas di [batas informasi](ALUR.md#batas-informasi).

## Paket kerja

Setiap baris dapat menjadi satu atau beberapa PR terfokus. Nomor menunjukkan urutan integrasi yang disarankan. Perkiraan dalam hari kerja satu pengembang yang mengenal repo, termasuk tes lokal dan satu putaran perbaikan. Pemilik menunjukkan bidang tanggung jawab. Durasi merupakan angka perencanaan awal, belum menjadi jadwal rilis.

| ID dan pemilik | Setelah | Hasil yang dapat ditinjau | Syarat selesai | Hari |
|---|---|---|---|---|
| **P0 · Produk dan QA** | Awal | Cocokkan revisi kerja dengan versi acuan. Simpan skenario sintetis dua arah kendali, clipboard tanpa izin, pengguna baru dan dua komputer bernama sama. Rekam acuan visual kedua tema. Ukur [U6 sebelum U1–U5](VALIDASI.md#uji-pengguna) untuk menghindari efek belajar. | Kasus lama bisa diulang. Catat hasil manusia yang tersedia dan tandai yang belum diuji. | 1–2 |
| **P1 · UI dan desktop Rust** | P0 | Terapkan tabel tindakan sesi di kartu, navigasi, menu bar, tray, pesan kegagalan pintasan dan panduan pemulihan. | Satu maksud per label, tujuan tepat, pemulihan tersedia saat berganti halaman. Uji K1–K4. | 2–3 |
| **P2 · UI berbagi** | P0 | Ganti *Sync enabled* yang berdiri sendiri dengan status izin per arah dan langkah perbaikan. Tampilkan batas konfirmasi penerimaan. | Izin yang kurang, sinkronisasi yang dijeda, dan komputer luring dapat dibedakan. Uji S1–S3. | 2–3 |
| **P3 · Navigasi dan QA** | P1, P2 | Pisahkan empat menu dari tujuh panel internal. Terapkan warna, tipografi, baris, penanda fokus dan navigasi Home/Devices dari [desain](DESAIN.md). Pertahankan rute, navigasi kembali dan fokus. | Semua fungsi lama terjangkau, notifikasi tepat tujuan, tanpa penangan kejadian ganda. Uji N1–N3 dan V3. | 4–6 |
| **P4 · Workspace** | P3 | Bangun peta dengan ilustrasi lokal dan sorotan penerima menurut status. Hubungkan pilihan perangkat ke daftar. Gunakan satu editor dengan tombol arah dan petunjuk tepi yang valid. | Peta tidak memindahkan input secara diam-diam. Draf aman saat monitor berubah. Uji W1–W4, V1, V2, V4 dan V5. | 6–9 |
| **P5 · Pairing dan izin** | P3 dan akses editor P4 | Satukan kedua jalur pairing, pilihan tujuan berbagi, ringkasan persetujuan, bantuan izin per OS dan percobaan kursor pulang-pergi. | Perintah dari setiap pihak persis sesuai dengan izin yang disetujuinya. Jalur file saja melewati izin input. Uji A1–A5. | 4–6 |
| **P6 · Sharing dan Broadcast** | P2, P3 | Tata ulang prioritas transfer dan clipboard, perjelas jangkauan berbagi teks, permintaan Broadcast dan penerima aktif. Perbaiki pesan engine yang mengasumsikan semua peer memakai pengendali. | Tawaran yang tepat bisa dijawab, tidak ada tujuan pengganti otomatis, hasil parsial tetap terlihat. Uji S1–S6, B1–B2 dan V2. | 3–5 |
| **P7 · Settings dan aksesibilitas** | P3–P6 | Rapikan pengaturan, informasi dukungan platform, fokus keyboard, pembaca layar dan teks bantuan. Periksa regresi visual empat menu dan dialog dalam kedua tema. Perbarui panduan serta contoh penggunaan. | Alur utama dapat diselesaikan pada jendela minimum dan pembesaran 200%. Uji N1–N3, X1–X3 dan V1–V5. | 3–5 |
| **P8 · QA dan rilis** | P7 | Jalankan pilot lintas perangkat, ulangi tugas pengguna, periksa pembaruan profil dan latih pemulihan versi. | Laporan 32 skenario dan 6 tugas pengguna, kegagalan kritis ditutup, dan keputusan tertulis untuk melanjutkan atau menahan rilis. | 3–5 |

**Total gabungan 28–44 hari kerja untuk satu pengembang.** Tiga tahap memerlukan sekitar 5–8, 14–21, dan 9–15 hari. Dari estimasi awal UX 24–37 hari, tambahan desain mencakup 1–2 hari di P3 untuk komponen dan tema, 2–3 hari di P4 untuk ilustrasi dan sorotan dinamis, serta 1–2 hari di P7 untuk pemeriksaan visual. Biaya navigasi, pairing dan tindakan sesi dihitung sekali.

Estimasi mencakup upaya aktif, di luar waktu menunggu peserta, ketersediaan perangkat, penandatanganan paket serta perbaikan engine besar. Bila daftar calon penerima otomatis yang presisi dipilih, alokasikan tambahan awal 2–4 hari untuk perluasan IPC dan tes kontrak. Setelah P2, ulangi U4 pada prototipe untuk memutuskan apakah data tambahan dibutuhkan.

P1 dan P2 dapat berjalan bersamaan. Setelah P3, kerjakan P4 dan P6 paralel. Mulai dialog P5 begitu kontrak navigasi tersedia, lalu integrasikan percobaan kursor setelah P4. Satu pemilik menggabungkan perubahan di `app.js` dan pengujian navigasi. Setiap paket menyertakan aksesibilitas serta tesnya sendiri. P7 menyelesaikan pemeriksaan lintas alur.

## Strategi teknis

**Sebelum mulai**, periksa perubahan sejak `92f7291`, khususnya kontrak status, penyimpanan izin, diagnosis jaringan dan pengujian navigasi. Jalankan lagi skenario yang relevan di revisi integrasi. Jika perilaku sudah benar, cukup buktikan dan pertahankan tes regresinya. Perbarui estimasi berdasarkan selisih aktual.

1. **Turunkan status dari satu sumber.** Gunakan [AppState](../../src/engine/api.rs) melalui [state.js](../../desktop/ui/lib/state.js). Buat fungsi murni untuk memilih pesan dan tindakan sesi, kelayakan per perangkat, dan izin berbagi. Masukkan snapshot sintetis yang sama ke tes JS dan [tray Rust](../../desktop/src/tray.rs). Hindari dua salinan status yang berubah sendiri.
2. **Pisahkan navigasi dan pemasangan panel.** Di [index.html](../../desktop/ui/index.html), [app.js](../../desktop/ui/app.js) dan [navigation.js](../../desktop/ui/lib/navigation.js), bedakan daftar menu dari daftar modul yang diinisialisasi. Pasang *Home* dan *Devices* sebagai dua tampilan Workspace dengan modul `devices` sebagai pengelola perangkat yang sama. Gunakan `transfer` untuk Sharing. Pertahankan tujuh modul saat transisi. Pengarah rute menentukan menu induk, subhalaman, ID tujuan, fokus dan asal. Simpan asal di memori jendela. Hindari memuat ulang WebView ketika berpindah tugas.
3. **Pertahankan perilaku panel yang ada.** Gunakan [fungsi geometri yang sama](../../desktop/ui/lib/geometry.js) untuk peta ringkas dan editor. Pertahankan satu pemilik permintaan pairing, satu pemilik penemuan LAN dan satu alur transfer. Hubungkan visibilitas subhalaman ke `hidden` panel, pemeriksaan izin, penangan tombol dan pengukuran ulang ukuran peta. Buka kembali halaman tanpa menduplikasi timer, langganan atau perintah.
4. **Pisahkan tampilan dari perubahan yang disimpan.** Navigasi, pemilihan kartu, bantuan dan percobaan tidak boleh menulis profil. Gunakan perintah yang ada untuk perubahan eksplisit. Pertahankan data perangkat, izin, opsi per peer, pengaturan yang belum disimpan dan pemeriksaan konflik layout. UI memandu. Engine tetap memutuskan apakah perintah diizinkan.
5. **Ubah tes bersama navigasi.** [Harness Node](../../desktop/ui-tests/harness.mjs), [uji mandiri Tauri](../../desktop/ui/selftest.js), [pemeriksa laporan](../../desktop/ui-tests/check-webview.py) dan [WebKit](../../desktop/ui-tests/webkit.swift) saat ini mengaitkan panel internal dengan tombol utama. Uji empat menu sekaligus akses ke tujuh fungsi lama melalui interaksi pengguna. Pertahankan pemeriksaan pemasangan, fokus, zoom, galat konsol dan pembongkaran panel di [CI](../../.github/workflows/ci.yml).

## Tahap peluncuran

**Penyesuaian terhadap rencana awal** — Kode sekarang hanya memuat susunan baru. Untuk membandingkan kedua versi saat pilot, gunakan build acuan `d95dc03` dan build kandidat secara terpisah. Siapkan paket pemulihan yang kompatibel sebelum memperluas pilot. Tabel ini mendokumentasikan usulan peluncuran semula.

| Tahap | Kandidat | Keputusan |
|---|---|---|
| **1 · Kejelasan** | P0–P2 dengan navigasi yang ada | Bisa dirilis terpisah jika skenario kendali dan izin lulus. Perbarui teks panduan yang terdampak saat itu juga. |
| **2 · Workspace dan penyiapan** | P3–P5 pada paket uji. Gunakan pilihan saat membangun paket untuk membandingkan susunan lama dan baru. | Pertahankan susunan lama sebagai pilihan bawaan selama pengujian internal. Lanjutkan setelah V1–V5 lulus pada cakupan tahap ini, target U6 terpenuhi, U1–U3 aman dan semua fungsi lama ditemukan. |
| **3 · Kandidat rilis** | P6–P8, matriks regresi lengkap, paket dari revisi yang sama pada semua mesin pilot | Jadikan susunan baru sebagai bawaan setelah kriteria pilot terpenuhi. Pertahankan jalur lama selama satu siklus evaluasi dan hapus setelah tidak diperlukan lagi. |

**Jika perlu memulihkan versi sebelumnya.** Hentikan perluasan bila terjadi salah tujuan, izin berubah tanpa persetujuan, input tertahan, penimpaan berkas, atau fungsi pemulihan menghilang. Reproduksi dengan data sintetis. Bangun paket korektif dari kode yang kompatibel dengan susunan lama dan pertahankan perbaikan P1–P2. Jangan mengembalikan profil lama secara otomatis karena bisa membatalkan pencabutan izin terbaru. Ikuti [prosedur pembaruan dan pemulihan](../troubleshooting.md) dan ulangi kasus gagal serta uji dasar sebelum melanjutkan.

## Hasil akhir yang diserahkan saat implementasi

- Acuan visual kedua tema, ukuran normal dan minimum, pembesaran 100% dan 200%, beserta hasil [V1–V5](VALIDASI.md#regresi-visual). Simpan mockup sumber sebagai arsip. Catat keputusan jika produk berbeda dari prototipe.
- Antarmuka desktop, tray, penanganan galat dan bantuan konsisten untuk empat menu. Seluruh tindakan lama tetap memiliki jalur yang bisa ditemukan.
- [README](../../README.md), [panduan masalah](../troubleshooting.md), [Tailscale](../../desktop/TAILSCALE.md) dan langkah di [prosedur uji fisik](../gerbang/README.md) memakai label yang benar untuk paket yang diuji. Sesuaikan dokumen kontrak hanya bila kontrak berubah.
- Laporan hasil menyebut revisi, cakupan otomatis, hasil per tugas pengguna, bukti fisik per arah, masalah yang masih terbuka, keputusan rilis, dan paket pemulihan yang kompatibel. Jangan memperbarui status dukungan platform tanpa bukti yang dipersyaratkan.
