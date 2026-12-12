# Audit Tetituts · 12 Desember 2026

Temuan di bawah merekam kondisi awal pada `2792e67`. Lihat [hasil implementasi dan verifikasi](IMPLEMENTATION.md) untuk perubahan sesudah audit.

**Rekomendasi** — Selesaikan empat masalah persetujuan, tujuan pengiriman, dan kendali sesi sebelum memperluas uji coba. Pertahankan desain dasar aplikasi. Perubahan paling bernilai ada pada keputusan yang dibuat pengguna dan hasil yang benar-benar dijalankan.

Audit mencakup revisi `2792e672facb9b3ed42a3fc7ef333380f5e1a367` di `main`. Nomor baris di bawah merujuk ke revisi tersebut. [Rencana perbaikan](PLAN.md) memuat urutan pekerjaan dan syarat lulus. [Catatan pengujian](VERIFICATION.md) memisahkan hasil tes standar, eksperimen audit, dan hal yang masih perlu diuji secara fisik.

| Prioritas | Jumlah | Dampak | Tindakan yang disarankan |
|---|---:|---|---|
| P1 | 4 | Kendali, persetujuan, tujuan atau nama file dapat berbeda dari yang dimaksud pengguna | Perbaiki lebih dahulu dan tambahkan tes yang gagal pada revisi ini |
| P2 | 8 | Pilihan lama, hasil parsial, status menyesatkan, atau pemulihan terhambat | Selesaikan sebelum memperluas penggunaan harian |
| P3 | 2 | Pengaturan tidak relevan dan ruang kerja sempit pada pembesaran tinggi | Sertakan dalam perbaikan aksesibilitas dan navigasi |

**Batas kesimpulan.** Penelusuran mengikuti alur berisiko dari panel, perintah Tauri, engine Rust, hingga adapter platform yang terkait. Audit ini berbasis risiko. Tidak semua baris, platform, atau kombinasi perangkat diuji. Simulasi memakai profil dan data uji. Tidak ada perubahan pada aplikasi terpasang, izin sistem, data pengguna, maupun kode produk.

## P1 · Keputusan yang harus konsisten

### 01 · Perangkat bisa menerima kendali biasa saat masih terkunci

**Terulang dalam uji dua engine lokal.** Perangkat tujuan menolak permintaan saat menerima `Locked`. Setelah `WillSleep` dan `DidWake`, permintaan baru dari perangkat yang sudah dipasangkan dan diizinkan menghasilkan `controlled_by = Some`, meski belum ada `Unlocked`. Tidak ada input yang dikirim ke layar kunci fisik. Eksperimen hanya membuktikan keputusan internal Tetituts.

Di [penanganan sesi](../../src/engine/mod.rs#L3761), bangun dari tidur menghapus `locked` sementara `screen_locked` tetap benar. [Pemeriksaan hak kendali](../../src/engine/mod.rs#L3456) memakai kedua status hanya untuk shared pointer. Broadcast juga mengikuti jalur biasa, sehingga perlu tes tersendiri. [Kontrak lama](../kontrak/perubahan-g0b.md#L247) mencatat perbedaan ini. Samakan keputusan semua mode dan perbarui kontraknya bersama tes.

### 02 · Menghapus centang setelah konfirmasi tidak mengubah izin yang dikirim

**Terulang di WebKit.** Di sisi penerima, pilih **Codes match** dengan izin kontrol aktif. Saat menunggu perangkat lain, hapus centangnya. Kotak kini kosong, sedangkan satu-satunya panggilan `pairing_confirm` berisi `control: true`. Pengguna dapat mengira izin sudah dicabut. Uji ini tidak menyelesaikan pairing fisik.

[Pembuatan tombol](../../desktop/ui/panels/devices.js#L394) mengunci kedua jawaban, tetapi [kolom izin dan peran](../../desktop/ui/panels/devices.js#L422) tetap aktif setelah [salinan pilihan dikirim](../../desktop/ui/panels/devices.js#L453). Pertahankan satu ringkasan izin yang dikirim hingga ada hasil. Saat pengiriman gagal, kembalikan kemampuan mengedit dan fokus ke dialog.

### 03 · Dua komputer bernama sama sulit dibedakan sebelum mengirim

**Terulang di WebKit.** Dua perangkat dengan ID berbeda, nama *Office PC* dan folder *Downloads* menghasilkan dua tujuan identik. Keduanya memiliki nama aksesibel *Select: Office PC*. Tombol clipboard juga sama. Aplikasi memakai ID untuk mengirim, tetapi pengguna tidak memiliki informasi cukup untuk memilih ID yang tepat. Tidak ada bukti salah rute oleh transport.

[Daftar tujuan dan tinjauan pengiriman](../../desktop/ui/panels/transfer.js#L334), [clipboard](../../desktop/ui/panels/transfer.js#L673), dan [Broadcast](../../desktop/ui/panels/broadcast.js#L134) perlu pembeda konsisten. Tampilkan alias lokal atau potongan ID yang unik saat nama bertabrakan, juga dalam label aksesibel dan konfirmasi. Hindari penomoran berdasarkan urutan daftar.

### 04 · Konflik campuran dapat menyimpan file tanpa pilihan yang sah

**Terulang dengan penyimpanan nyata di direktori sementara macOS.** Dua file berbenturan. Nama lama `a.txt` dibebaskan dengan memindahkan file yang sudah ada. Pengguna memilih nama cadangan internal `.tetituts-x` untuk A dan nama sah `b2.txt` untuk B. Hanya pilihan B lolos validasi engine. Penyimpanan tetap menerbitkan A sebagai `a.txt` dan B sebagai `b2.txt`. Kedua file lama tetap utuh. Masalahnya adalah keputusan menyimpan A tanpa persetujuan ulang.

[UI](../../desktop/ui/panels/transfer.js#L53) dan [perintah desktop](../../desktop/src/cmd_sharing.rs#L135) menerima nama yang ditolak [validator penyimpanan](../../src/transfer_storage.rs#L60). [Manajer transfer](../../src/transfer_mgr.rs#L841) menyaring pilihan yang salah. [Pekerja](../../src/engine/sharing/xfer.rs#L1855) lalu meneruskan daftar parsial ke penyimpanan, yang menganggap entri tanpa pilihan sebagai `Keep` di [Unix](../../src/transfer_storage.rs#L1020) dan [Windows](../../src/transfer_storage.rs#L1814). Tes [pilihan campuran](../../src/transfer_mgr.rs#L4601) berhenti sebelum memeriksa disk. Pisahkan aturan publikasi awal dari percobaan ulang. Pertahankan jaminan tidak menimpa file.

## Bukti visual

Tangkapan berikut berasal dari WebKit macOS pada 520 × 560 dengan data sintetis. Kode pairing dan nama perangkat merupakan contoh. Buka gambar untuk melihat ukuran penuh.

| [02 · Menunggu konfirmasi](evidence/pairing.png) | [03 · Dua tujuan identik](evidence/same-name.png) | [05 · Pilihan nama lama](evidence/rename.png) |
|---|---|---|
| ![Izin kontrol terlihat kosong saat menunggu konfirmasi](evidence/pairing.png) | ![Dua Office PC dan dua tombol pengiriman clipboard identik](evidence/same-name.png) | ![Kolom menampilkan final.pdf tetapi pilihan yang dikirim tetap first.pdf](evidence/rename.png) |
| Permintaan yang terkirim masih mengizinkan kontrol. | Nama dan folder sama, ID perangkat berbeda. | Kolom dan ringkasan pilihan berbeda setelah pengiriman. |

## P2 · Hasil operasi dan pemulihan

### 05 · Edit kedua tetap mengirim nama pertama

**Terulang di WebKit.** Ketik `first.pdf`, pilih **Rename**, ubah menjadi `final.pdf`, lalu pilih **Apply choices**. Kolom menampilkan nama kedua. Ringkasan kecil dan argumen IPC tetap memakai nama pertama. Setelah **Skip**, mengetik nama juga dapat meninggalkan pilihan lewati. [Input hanya memperbarui draf](../../desktop/ui/panels/transfer.js#L410), sedangkan [pengiriman membaca pilihan tersimpan](../../desktop/ui/panels/transfer.js#L442). Batalkan pilihan lama saat isi berubah, jelaskan langkah berikutnya dan tahan pengiriman sampai valid.

### 06 · Pembatalan menyembunyikan file yang sudah tersimpan

**Terulang di direktori sementara.** A berhasil disimpan, B mengalami konflik. Setelah pembatalan, A masih ada, B lama tetap utuh, tetapi hasil menjadi `Cancelled` dan [panel hanya menulis *Canceled*](../../desktop/ui/panels/transfer.js#L508). [Hasil per file](../../src/transfer_mgr.rs#L1303) dibersihkan ketika [transfer berakhir](../../src/transfer_mgr.rs#L1698). Penelusuran [batas waktu 300 detik](../../src/engine/sharing/xfer.rs#L79) dan [pembatalan otomatis](../../src/engine/sharing/xfer.rs#L2854) memperlihatkan jalur yang sama untuk konflik tanpa jawaban. Pertahankan ringkasan hasil dan beda alasan berhenti. Hindari menghapus file yang telah terbit.

### 07 · Clipboard dapat terus menampilkan *Sending*

**Terulang dengan transport tiruan.** Antrean menolak penawaran teks dengan `Backpressure`. Meski tidak ada pesan yang terkirim, status tetap `Sending` hingga waktu simulasi dimajukan satu jam. [Antrean normal](../../src/link.rs#L470) dapat mengembalikan kegagalan ini. [Penanganan galat](../../src/engine/sharing/clip.rs#L264) memberi hasil gagal untuk file, sementara [pengirim teks](../../src/clip_sync.rs#L2180) hanya menyimpan tujuan dan versi. [Pemeriksaan waktu](../../src/clip_sync.rs#L1819) tidak menetapkan tenggat jawaban teks. Bedakan gagal masuk antrean dari sudah terkirim tetapi belum dikonfirmasi. Jangan kirim ulang isi clipboard tanpa keputusan baru.

### 08 · Broadcast ditolak, tetapi aplikasi masih menganggap sesi aktif

**Terulang dengan dua engine lokal.** Pemeriksaan kesiapan restart berhasil sebelum Broadcast. Setelah satu-satunya tujuan terkunci menolak, fokus tetap lokal dan tujuan tidak dikendalikan. Tiga pemeriksaan berjarak satu detik semuanya mengembalikan `sesi_aktif`. [Status Broadcast disiapkan sebelum persetujuan](../../src/engine/mod.rs#L2339). [Penolakan](../../src/engine/mod.rs#L3560) hanya menandai anggota keluar. Jika fokus tidak pernah berpindah, [pembersihan saat perubahan fokus](../../src/engine/mod.rs#L3507) dapat terlewat. [Pemeriksaan kesiapan](../../src/engine/mod.rs#L1473) memblokir [restart aplikasi](../../desktop/src/cmd_state.rs#L440). Akhiri percobaan secara eksplisit saat semua anggota selesai, termasuk bila tak satu pun bergabung.

### 09 · Petunjuk pembaruan tidak cukup untuk shared pointer

**Penelusuran kode dan tes yang ada.** [Pemeriksaan awal](../../desktop/src/cmd_update.rs#L155) meminta pengguna membawa pointer ke komputer ini dan [menganggap pemegang siap](../../desktop/src/cmd_update.rs#L690). Padahal [engine menolak kedua peran](../../src/engine/control.rs#L5372) saat komputer lain masih mengikuti. [Unduhan](../../desktop/src/cmd_update.rs#L285) dapat berlangsung sebelum pemeriksaan akhir oleh [pemasang](../../desktop/src/cmd_update.rs#L211). Tampilkan alasan dari engine sebelum mengunduh dan tindakan yang mengakhiri sesi. Tetap periksa lagi sebelum instalasi. Ini berlaku untuk paket dengan updater aktif.

### 10 · Galat pelepasan input tetap memblokir pengendali setelah pemulihan

**Terulang dengan adapter tiruan.** Pada siklus pertama, pelepasan dipaksa gagal. Fokus sudah lokal tetapi adapter masih menahan input. Pada siklus kedua, pelepasan berhasil dan adapter kembali ke `Observe`. Pengendali tetap menolak persiapan restart. Kedua siklus pembanding tanpa galat lolos. Tidak ada pengujian penahanan input fisik.

[Galat pelepasan](../../src/engine/control.rs#L1695) mengaktifkan `release_failed`. [Pemeriksaan kesiapan](../../src/engine/control.rs#L1077) terus membacanya. Pengosongan setelah inisialisasi berada di [penyerahan shared pointer](../../src/engine/control.rs#L1378). Adapter macOS [dapat mengembalikan batas waktu](../../platform/macos/src/capture.rs#L1754). Pulihkan status hanya setelah adapter mengonfirmasi input sudah aman.

### 11 · Status sinkronisasi dan pengiriman muncul terlalu dini

**WebKit dan penelusuran kode.** Dengan nol perangkat lain dan revisi lokal tersimpan, Layout menulis [*Synced to connected devices*](../../desktop/ui/panels/layout.js#L236). [Revisi dibuat saat menyimpan](../../src/engine/mod.rs#L2267) dan [pencatatan pengiriman](../../src/engine/mod.rs#L1874) hanya membuktikan pesan masuk antrean. Tampilkan *Saved on this computer* sampai tersedia bukti lebih kuat.

Di Files, [antrean, penyusunan daftar file dan penawaran](../../src/transfer_mgr.rs#L462) menjadi satu status. [Tes transfer ketiga](../../src/transfer_mgr.rs#L3322) menunjukkan pekerjaan masih di komputer sumber saat [UI menyatakan sedang menunggu penerima](../../desktop/ui/panels/transfer.js#L503). Tampilkan *Queued* dan *Preparing files* sesuai tahap sebenarnya.

### 12 · Pintasan mengantar ke panel, tetapi formulir tetap tertutup

**Terulang di WebKit.** [Connect by address](../../desktop/ui/panels/devices.js#L652) memfokuskan panel Connections. [Formulir manual](../../desktop/ui/panels/connect.js#L394) tetap tertutup. [Manage permissions](../../desktop/ui/panels/transfer.js#L358) juga meninggalkan [detail perangkat](../../desktop/ui/panels/devices.js#L225) tertutup. Teruskan konteks lewat [navigasi](../../desktop/ui/app.js#L131), buka bagian yang diminta dan fokuskan kolom atau izin yang tepat. [Enter address instead](../../desktop/ui/panels/connect.js#L368) sudah memberi contoh yang baik.

## P3 · Relevansi dan aksesibilitas

### 13 · Sistem menyarankan izin untuk fitur yang tidak tersedia

**Terulang di WebKit dengan data dukungan simulasi.** Saat BLE berstatus `not-in-build` dan Bluetooth ditolak, Settings menonaktifkan BLE. [System permissions](../../desktop/ui/panels/onboarding.js#L270) tetap menampilkan *Permission needed* dan *Open System Settings* walau menjelaskan sifat opsionalnya. [Wayland tetap dapat dipilih](../../desktop/ui/panels/settings.js#L302) pada Mac meski [hanya dipakai Linux](../../desktop/src/runtime.rs#L423). Gunakan kemampuan paket dan platform yang sama di semua panel. Jangan meminta izin yang tidak dapat dipakai.

### 14 · Navigasi mengambil sebagian besar layar pada pembesaran 200%

**Terukur di WebKit.** Pada jendela minimum 520 × 560, pembesaran 200% menyisakan 260 × 280 piksel CSS. Navigasi dan jarak atas mengambil sekitar 219 piksel sebelum panel. [Tampilan awal Settings](evidence/zoom.png) hanya memperlihatkan judul dan bagian atas kartu. Di Files, bagian bawah tombol **Accept** berada di y=439, dibanding y=331 dalam tinggi 560 pada [ukuran biasa](evidence/offer.png). Pengguliran tetap tersedia. [Navigasi sempit](../../desktop/ui/style/base.css#L338) perlu pola ringkas yang mempertahankan nama panel, jumlah tawaran dan akses keyboard. Tinjau juga pemenggalan label monitor saat peta menyempit.

## Kualitas kode dan cakupan pengujian

- **Pertahankan batas antarbagian.** [Antarmuka IPC](../../desktop/ui/lib/ipc.js), [simulasi komponen](../../desktop/ui-tests/harness.mjs), [perangkat uji engine](../../src/testkit/) dan penyimpanan tanpa penimpaan memungkinkan pengujian tanpa menyentuh profil pengguna. Tampilan batas waktu tawaran, **Accept** dan **Decline** sudah terlihat di jendela minimum pada pembesaran standar.
- **Tempatkan aturan pada pemilik datanya.** Temuan 01, 04, 08, 09 dan 11 melibatkan lebih dari satu representasi status. Untuk sesi gunakan keputusan engine, untuk nama file gunakan validator penyimpanan, untuk UI gunakan hasil perintah dan tahap yang dapat dibuktikan. Hindari logika baru yang menebak hasil dari tombol terakhir.
- **Pisahkan perubahan kecil berdasarkan perilaku.** Empat berkas Rust terpanjang di engine memuat 4.698–5.452 baris per berkas termasuk tes. [Kontrol](../../src/engine/control.rs#L2978) dan [transfer](../../src/transfer_mgr.rs#L2697) menyertakan banyak tes di bagian akhir. Prioritaskan isolasi aturan transisi yang bermasalah. Jumlah baris saja tidak cukup untuk membenarkan penulisan ulang.
- **Tutup celah antara tes dan penggunaan.** [CI](../../.github/workflows/ci.yml#L157) membangun varian uji macOS dan [menjalankan tes Node](../../.github/workflows/ci.yml#L205). Pemeriksaan DOM tiruan belum memastikan fokus, visibilitas, dan argumen pengiriman tetap sinkron di WebView. Jalankan [uji WebView bawaan](../../desktop/ui/selftest.js) dengan skenario baru dan pertahankan tes lintas lapisan sampai disk.
- **Pisahkan kelulusan kode, paket, dan perangkat.** [Pemeriksaan produksi](../../desktop/packaging/release_gate.py#L195) mengikat bukti QA ke identitas kandidat. [Matriks dukungan](../../desktop/support-matrix.json) masih memiliki 96 dari 96 entri `pending-validation`. Ini berarti bukti fisik belum tercatat sebagai lulus untuk kombinasi tersebut. Beberapa fitur juga belum diimplementasikan. Jangan mengubah status hanya berdasarkan tes lokal.
