# Audit UI/UX Tetituts Desktop

Pengirim kini meninjau nama berkas dan tujuan sebelum mengirim. Pada jendela 520 × 560, penerima dapat langsung memilih **Terima** atau **Tolak** dari kartu teratas. [Tampilan setelah perbaikan](kiriman-masuk-setelah-perbaikan.png)

## Verifikasi setelah perbaikan

Antigravity Orchestrator (Neon) memberi putusan **BERSIH** pada review ketiga. Seluruh 15 temuan audit awal telah diperbaiki. Dua putaran pertama menghasilkan enam temuan lanjutan, satu kesalahan urutan status papan klip, dan tambahan cakupan tes notifikasi. Setelah perbaikannya diperiksa ulang, Neon menyatakan tidak ada temuan tersisa dalam lingkup audit.

- Di Chromium, membatalkan draf menghasilkan nol tawaran. Pengguna dapat membatalkan pemilih berkas, mencoba lagi setelah pengiriman gagal, dan memilih berkas berikutnya lewat keyboard. Galat konfirmasi pemasangan terlihat di dalam dialog yang masih terbuka.
- Jika teks papan klip sekaligus disalin ke komputer lokal dan diteruskan ke komputer lain, status pengiriman menunggu jawaban komputer tujuan. Tes juga mencakup balasan yang terlambat, koneksi terputus, dan pencabutan izin selama pengiriman. Tes notifikasi memeriksa nama pengirim, identitas tawaran, status jendela, dan pencegahan pemberitahuan ganda.
- Sebanyak 332 tes UI, 114 tes desktop Rust, dan 964 tes mesin lulus. Tes tambahan mengirim berkas 1 GiB dan memverifikasi kesamaan hash sumber serta hasil terima. Seluruh 26 pemeriksaan WebView di macOS lulus tanpa galat konsol. WebView menggunakan data simulasi. Pengujian ujung ke ujung pada dua komputer fisik, notifikasi sistem Windows, dan pembaca layar belum dilakukan.

## Audit kedua (revisi `601bd21`)

Audit kedua menemukan 16 masalah. Codex Astra (GPT-6.2 Astra, effort Ultra) meninjau perbaikannya dalam 18 putaran dan memberi putusan **BERSIH** pada putaran terakhir.

- **Berkas.** Tawaran masuk kini menampilkan ukuran dan sisa waktu menjawab dari jam monoton engine (`answer_in_ms`). Riwayat bisa disembunyikan. Konflik nama bisa diselesaikan untuk semua berkas sekaligus. Di macOS dan Windows, **Tampilkan berkas** menyorot berkas dari folder tempat tawaran itu benar-benar disimpan. Fitur ini sengaja tidak tersedia di Linux karena `xdg-open` hanya menerima nama jalur dan dapat menjalankan berkas.
- **Perangkat.** Label izin kini menyebut siapa melakukan apa kepada siapa. **Kendalikan** dinonaktifkan dengan alasan bila pasti gagal. Status **Mencoba menyambung** berasal dari engine (`connecting`). Kandidat dengan beberapa alamat bisa dipasangkan lewat alamat lain. Rincian keamanan pemasangan dipindahkan ke **Detail keamanan**.
- **Pengaturan.** Pintasan yang hanya memakai Shift ditolak oleh engine, dan pintasan lama seperti itu diganti dengan bawaan. Penanda perubahan memakai revisi pengaturan dari engine (`settings_rev`), sehingga snapshot lama tidak membuat suntingan tampak tersimpan dan pembaruan aplikasi tidak terpasang sebelum perubahan disimpan.
- **Tata letak dan Siaran.** **Terapkan** dan **Batal** nonaktif bila tidak ada perubahan. Tombol **Mulai siaran** yang nonaktif kini menjelaskan apa yang kurang.
- **Dipertahankan.** Label “Belum terverifikasi pada perangkat nyata” tetap tampil karena diwajibkan plan (L‑17/WS‑53).

Verifikasi lokal: 398 tes UI, 967 tes engine, 118 tes desktop, dan 26 pemeriksaan WebView macOS lulus. Clippy bersih. Pengujian dengan dua komputer fisik, Windows, Linux, dan pembaca layar belum dilakukan.

## Kondisi sebelum perbaikan

Risiko terbesar ditemukan pada alur berkas. Menjatuhkan berkas di halaman Perangkat bisa langsung mengirim tawaran ke komputer lain. Pada komputer penerima, pengguna yang sedang membuka Perangkat bisa melewatkan batas waktu 60 detik tanpa melihat permintaannya.

Audit mencakup ketujuh panel pada revisi `364dbf7`. Antarmuka dirender di Chromium pada 1140 × 800 piksel dalam tema terang dan 520 × 560 piksel dalam tema gelap. Interaksi diuji menggunakan data perangkat simulasi. Perilaku tray, batas waktu, penyimpanan, dan peralihan kendali ditelusuri di kode Rust. Seluruh 312 tes UI yang tersedia lulus. Pengujian dengan dua komputer fisik, dialog izin sistem operasi, dan pembaca layar berada di luar cakupan verifikasi ini.

## Temuan prioritas tinggi

| Alur | Yang dialami pengguna | Perubahan dan cara memeriksanya |
|---|---|---|
| **1. Mengirim berkas** | Dengan satu komputer tujuan yang dapat menerima kiriman, jatuhkan berkas saat **Perangkat** terbuka. Aplikasi langsung mengirim tawaran. Nama penerima baru muncul dalam pemberitahuan setelah tindakan terjadi. [Penanganan berkas](../../desktop/ui/panels/transfer.js#L182) | Tampilkan tujuan dan nama berkas sebelum mengirim. Di luar panel Berkas, arahkan pengguna ke konfirmasi. Sediakan **Pilih berkas** agar alur yang sama dapat diselesaikan dengan keyboard. Uji bahwa membatalkan konfirmasi menghasilkan nol tawaran. |
| **2. Menerima berkas** | Dengan penerimaan otomatis mati, tawaran masuk saat **Perangkat** terbuka tidak menghasilkan pemberitahuan di halaman itu. **Terima** dan **Tolak** baru terlihat setelah pengguna membuka **Berkas**. Tenggatnya 60 detik. [Tindakan penerima](../../desktop/ui/panels/transfer.js#L345) · [Tenggat](../../src/transfer_mgr.rs#L41) | Tampilkan nama pengirim dan tombol **Lihat kiriman** dari semua panel. Saat jendela tersembunyi, gunakan pemberitahuan sistem. Membuka kiriman harus langsung memperlihatkan permintaan yang menunggu, termasuk pada ukuran minimum. |
| **3. Memilih tujuan siaran** | Pada dua skenario izin satu arah, daftar tujuan memberi hasil terbalik. PC yang mengizinkan kendali dan siaran terkunci bila izin siaran lokal mati. Sebaliknya, PC bisa dipilih ketika hanya sisi lokal yang memberi izin. [Penilaian oleh UI](../../desktop/ui/panels/broadcast.js#L7) · [Izin yang dipakai mesin](../../src/engine/mod.rs#L1647) | Gunakan izin kendali dan siaran yang diberikan **komputer tujuan**. Sebut nama komputer tempat izin perlu diubah. Uji kedua arah secara terpisah agar pengguna tidak perlu memberi izin balik untuk memulai siaran. |
| **4. Menyusun monitor** | Dengan dua komputer tersimpan dan satu sedang offline, **Susun otomatis → Terapkan** mengirim susunan yang hanya berisi komputer lokal. Posisi komputer offline hilang dari dokumen yang disimpan dan disinkronkan. [Data uji](../../fixtures/layout/monitor-offline.json) · [Susun otomatis](../../desktop/ui/panels/layout.js#L413) · [Penyimpanan](../../src/engine/mod.rs#L1938) | Pertahankan posisi monitor offline ketika menyusun layar yang terdeteksi. Setelah komputer kedua tersambung kembali, periksa bahwa posisi lamanya masih tersedia. |
| **5. Menjeda berbagi dari tray** | **Jeda berbagi** hanya menjeda papan klip. Ikon jeda menggantikan indikator kendali meski mouse dan keyboard masih diteruskan. Pengguna dapat mengira sesi kendali sudah berhenti. Temuan ini berasal dari implementasi tray. [Label](../../desktop/src/tray.rs#L213) · [Perintah](../../desktop/src/tray.rs#L546) · [Prioritas ikon](../../desktop/src/tray.rs#L52) | Gunakan label **Jeda papan klip** dan pertahankan indikator kendali selama sesi berlangsung. Uji keduanya bersamaan saat komputer lain sedang dikendalikan. |
| **6. Menyiarkan mouse ke monitor tertentu** | Pilih monitor kedua, lalu tukar urutan dua monitor dalam data perangkat. **Mulai siaran** masih mengirim indeks kedua, yang sekarang merujuk ke layar berbeda. Jumlah monitor tetap sama sehingga peringatan tidak muncul. [Pemilihan tujuan](../../desktop/ui/panels/broadcast.js#L69) · [Perubahan daftar monitor](../../desktop/ui/panels/broadcast.js#L219) | Simpan pilihan menggunakan ID monitor yang stabil. Jika monitor yang dipilih hilang, minta pengguna memilih kembali sebelum mengirim gerakan mouse. |

![Halaman Perangkat masih aktif saat pemberitahuan mengonfirmasi bahwa tawaran sudah dikirim ke PC Kantor.](kirim-dari-perangkat.png)

## Hambatan pada pemasangan, kendali, dan aksesibilitas

| Alur | Temuan | Perbaikan |
|---|---|---|
| **Menemukan komputer pertama** | Bila pencarian LAN gagal, Perangkat mengatakan “Belum ada perangkat ditemukan”. Penyebab dan **Coba lagi** ada di Koneksi. Jalur manual meminta IP tujuan, tetapi komputer tujuan tidak menampilkan alamat LAN miliknya untuk disalin. [Daftar perangkat](../../desktop/ui/panels/devices.js#L448) · [Kegagalan pencarian](../../desktop/ui/panels/connect.js#L483) · [Alamat lokal yang tersedia](../../src/engine/mod.rs#L3516) | Tampilkan kegagalan dan **Coba lagi** di daftar yang sedang dilihat. Pada komputer yang menerima koneksi, sediakan **Salin alamat komputer ini** beserta port aktif. |
| **Mengaktifkan izin macOS lewat keyboard** | Fokuskan **Buka Aksesibilitas** dan tunggu satu pemeriksaan otomatis, sekitar 2,5 detik. Fokus kembali ke badan halaman walau status izin tetap sama. [Pemeriksaan berkala](../../desktop/ui/panels/onboarding.js#L151) · [Pembuatan ulang panduan](../../desktop/ui/panels/onboarding.js#L201) | Pertahankan tombol saat status sama. Jika status berubah, arahkan fokus ke langkah berikutnya yang relevan. |
| **Kembali setelah mengambil kendali** | **Kendalikan** langsung mengalihkan input. Tombol **Kembali ke komputer ini** muncul di layar sumber, sedangkan pintasan yang bisa digunakan saat mouse berada di tujuan dijelaskan di Pengaturan. [Tombol kendali](../../desktop/ui/panels/devices.js#L137) · [Pintasan](../../desktop/ui/panels/settings.js#L100) · [Pengalihan input](../../src/router.rs#L1529) | Tampilkan kombinasi tombol yang sedang dikonfigurasi di dekat **Kendalikan** sebelum pengguna memulai sesi. |
| **Merapatkan monitor dengan keyboard** | Dengan celah 3 piksel, satu tekanan panah bergerak 10 piksel dan ditolak karena layar akan tumpang tindih. Susunan bercelah tetap bisa diterapkan meski kursor tidak dapat melintas. [Gerakan panah](../../desktop/ui/panels/layout.js#L374) · [Syarat tepi tersambung](../../src/layout.rs#L204) | Sediakan aksi **Rapatkan tepi** melalui keyboard atau langkah satu piksel. Beri umpan balik ketika dua komputer online belum memiliki jalur kursor. |
| **Mengirim papan klip saat dijeda** | Tombol kirim tetap aktif dan panel menyatakan isi sudah dikirim. Mesin dapat menolak pengiriman saat dijeda dan menyampaikan kegagalan melalui pemberitahuan terpisah. [Pesan panel](../../desktop/ui/panels/transfer.js#L445) · [Hasil perintah](../../src/engine/sharing/clip.rs#L453) · [Pemeriksaan jeda](../../src/clip_sync.rs#L1001) | Jelaskan bahwa papan klip sedang dijeda di dekat tombol. Tampilkan keberhasilan setelah hasil pengiriman diketahui. |
| **Menyunting pengaturan saat penyimpanan berjalan** | Ketik nama A, pilih **Simpan**, lalu ketik B pada bidang yang sama sebelum penyimpanan selesai. Formulir kembali ke A dan menampilkan “Pengaturan disimpan”. Suntingan B hilang. [Penyelesaian simpan](../../desktop/ui/panels/settings.js#L216) | Pertahankan B sebagai perubahan yang belum disimpan. Hapus penanda perubahan hanya jika nilai saat ini masih sama dengan nilai yang dikirim. |

## Tampilan dan hierarki informasi

Dialog pemasangan memberi penekanan visual pada kode enam digit dan menjelaskan bahwa pengguna perlu mencocokkannya di kedua layar. Pada daftar Perangkat, teks **Terhubung** dan **Terputus** mendampingi penanda warna. Kedua pola ini layak dipertahankan untuk keputusan yang memerlukan kepastian.

- **Tindakan berbatas waktu perlu ditempatkan paling atas.** Pada jendela minimum, kartu Kirim berkas dan Papan klip muncul sebelum tawaran masuk. Dalam skenario di bawah, tombol **Terima** terpotong oleh batas bawah jendela dan baru terlihat utuh setelah digulir. Angkat kiriman yang perlu jawaban ke atas selama masih menunggu. [Urutan kartu](../../desktop/ui/panels/transfer.js#L113)
- **Indikator izin menutupi teks navigasi.** Pada lebar 520 piksel, titik merah menimpa huruf terakhir “Izin sistem”. Sediakan ruang di samping label dan sertakan status “perlu perhatian” pada nama aksesibelnya. [Posisi indikator](../../desktop/ui/style/base.css#L158)
- **Nomor layar fisik perlu terlihat juga pada peta.** Tombol **Tampilkan nomor monitor** memberi angka berurutan pada layar fisik, sementara kartu peta bertuliskan ID seperti `mac-utama` dan `win-1`. Di macOS, ID asli dapat berupa UUID. Gunakan nomor yang sama pada kartu, diikuti nama komputer. [Label kartu](../../desktop/ui/panels/layout.js#L142) · [Penomoran layar](../../src/engine/mod.rs#L1073) · [Identitas monitor macOS](../../platform/macos/src/monitors.rs#L7)

![Jendela Berkas 520 × 560 piksel dalam tema gelap. Permintaan masuk dan tombol persetujuannya berada di bawah kartu kirim dan papan klip.](berkas-jendela-minimum.png)

![Peta tiga monitor menampilkan ID mac-utama, win-1 dan win-2 di atas tombol Tampilkan nomor monitor.](1140-layout.png)
