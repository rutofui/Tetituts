# Perilaku antarmuka yang dituju

[Rencana dan urutan implementasi](README.md) · [Keputusan desain](DESAIN.md) · [Mockup](mockup-ui-ux.html) · [Skenario uji](VALIDASI.md)

Contoh menggunakan dua komputer sintetis. **A** adalah Mac mini tempat pengguna duduk dan **B** adalah MacBook di kanan. Nama di produk berasal dari [deviceLabel](../../desktop/ui/lib/device-label.js). Jika nama sama, tampilkan pembeda ID yang dapat dicocokkan sebelum pengguna memilih. Seluruh kalimat Inggris di bawah adalah usulan teks UI. Pada mockup, komputer lokal A adalah MacBook Pro dan tujuan awal B adalah HYPE-R. Peran dan ID menentukan perilaku di kedua contoh.

[Workspace](#workspace-sehari-hari) · [Pairing](#menambah-komputer) · [Sharing](#sharing) · [Broadcast dan Settings](#broadcast-dan-settings) · [Rute dan fokus](#rute-dan-fokus) · [Batas informasi](#batas-informasi)

## Workspace sehari-hari

Saat **A sudah terpasang dengan B**, buka *Workspace → Home*. Sediakan *Devices* di samping *Home*, termasuk pada lebar minimum. Tempatkan *Add device* di *Devices* dan beri akses langsung dari *Home* saat belum ada pasangan. Jika pengguna datang dari notifikasi transfer, hormati tujuan notifikasi. Jangan memindahkan pengguna yang sedang mengedit hanya karena komputer lain tersambung.

| Area dan tampilan | Apa yang ditampilkan | Perilaku |
|---|---|---|
| Status sesi global | Tujuan kendali atau pemegang pointer, satu aksi kembali dan pintasan sesuai konfigurasi | Selalu terjangkau dari keempat menu. Satu tombol kembali di jendela, satu padanan di tray. Jika ada dialog modal, pintasan darurat dan tray tetap tersedia. |
| Judul Workspace dan langkah berikutnya | *Workspace* dan satu kendala yang bisa ditindaklanjuti, misalnya *Allow control on MacBook* | Tampilkan aksi yang benar pada komputer ini. Bila tindakan diperlukan di B, berikan petunjuk untuk B. Jangan membuka pengaturan A seakan dapat mengubah B. |
| Home · Peta monitor | Komputer ini, layar yang terdeteksi, nama perangkat, tepi yang tersambung, serta status luring atau belum ditempatkan | Klik atau Enter memilih perangkat untuk melihat rincian dan aksi *Control {name}* bila tersedia. Kendali baru dimulai lewat tombol khusus atau perpindahan kursor yang dikonfigurasi. *Arrange displays* membuka editor. |
| Devices · Daftar perangkat | Nama unik, koneksi, tugas yang dapat dilakukan, dan tindakan perbaikan | Sediakan fungsi yang sama saat peta sulit dibaca. Detail memuat izin dua arah, sambung otomatis, penukaran Ctrl/Cmd, alamat, jalur dan diagnosis. Pisahkan *Disconnect* dari *Forget device* yang memerlukan konfirmasi. |
| Home · Ringkasan Sharing | Jumlah tindakan masuk, status jeda, izin kirim teks dan akses kirim berkas | *Manage* membuka Sharing. *Choose files…* membuka peninjauan dengan tujuan kosong. Jeda dan lanjut memakai status yang sama dengan Sharing. Jangan tampilkan isi clipboard. |

Di jendela **1140 × 800**, letakkan status sesi dalam baris tetap di bawah judul, di luar area gulir konten. Beri ruang utama kepada peta. Daftar dapat berdampingan bila label dan tindakan muat. Di **520 × 560**, gunakan satu kolom. Dahulukan ringkasan sesi, langkah berikutnya dan perangkat terpilih. Saat pembesaran membuat peta terlalu kecil, tampilkan daftar dengan akses ke editor dan nomor monitor. Pertahankan pemilih menu ringkas dan jumlah tindakan masuk. Ukur berdasarkan ruang yang tersedia, termasuk panjang nama dan skala teks.

### Aturan sesi dan tindakan

Terapkan dari atas ke bawah pada keadaan yang dilaporkan engine. Gunakan perintah di [cmd_control.rs](../../desktop/src/cmd_control.rs) dan periksa padanannya di [tray.rs](../../desktop/src/tray.rs). Perubahan label harus mencakup nama aksesibel, notifikasi dan bantuan.

| Keadaan | Status dan tindakan yang terlihat | Efek yang diminta |
|---|---|---|
| Data awal belum tersedia atau gagal dimuat | *Checking device status…* atau *Retry connection*. Berikan cara kembali melalui tray. | Blokir permintaan baru yang memerlukan status sah. Pertahankan cara menghentikan sesi, menolak permintaan atau kembali lokal. |
| `controlled_by.peer = B` | *Controlled by MacBook* atau *Receiving a broadcast from MacBook*. Tombol **Take back control**. | `take_over`. Jangan menawarkan aksi mengendalikan B selama A dikendalikan. |
| `pointer_on = B` | *Pointer is on MacBook*. Tombol **Bring pointer here**. | `focus_set` dengan target `local`. Mode berbagi pointer tetap aktif. |
| `pointer_on = A` | *Pointer is on this computer*. Sediakan akses pengaturan mode. | Tidak perlu tombol kembali. Jangan simpulkan posisi pada salah satu monitor A. |
| `focus.mode = remote` dengan `peer = B` | *Controlling MacBook*. Tombol **Return to this computer**. | `focus_set` dengan target `local`. Hilangkan *Control MacBook* yang berulang pada kartu B. |
| `focus.mode = broadcast` | *Starting Broadcast* jika belum ada anggota. Setelah aktif, *Broadcasting to 2 devices* dan jenis input. Tombol **Stop Broadcast**. | `broadcast_stop` di UI. Selaraskan hasil tray yang saat ini menggunakan `Focus(Local)`. Uji penghentian saat mulai, aktif dan sebagian berhasil. |
| Mode bersama aktif tanpa pemegang terkonfirmasi, tanpa sesi lain | *Pointer location unknown* dan *Check status*. | Baca ulang status. Jangan menandai layar, menganggap kursor lokal atau menawarkan aksi khusus pengikut sebelum ada pemegang. Pertahankan akses pemulihan melalui tray. |
| Lokal, tanpa sesi aktif | Kartu B dapat menawarkan **Control MacBook** jika syarat manual terpenuhi. | `focus_set` dengan target `peer` dan ID B. Tidak ada perpindahan hanya karena B tersambung atau dipilih. |

**Sorotan peta.** Jika B mengendalikan A, A yang menerima input dan B ditandai sebagai sumber. Jika A mengendalikan B, sorot B. Pada pointer bersama, tandai komputer pemegang yang dilaporkan. Untuk Broadcast, tandai hanya anggota aktif disertai jenis inputnya. Bila informasi hanya mengidentifikasi komputer, rangkum layar komputer itu sebagai satu kelompok. Pertahankan penanda lokal di A. Lihat [aturan tampilan](DESAIN.md#penanda-pada-peta).

Kirim satu permintaan per aktivasi. Matikan pengulangan permintaan yang sama selama menunggu. Saat [engine menerima perintah](../../src/engine/mod.rs), tampilkan status transisi. Tunggu perubahan `focus`, `controlled_by`, `pointer_on` atau pesan kegagalan. Jika tidak ada hasil yang meyakinkan, tawarkan pemeriksaan ulang yang membaca status tanpa mengulang perintah secara otomatis. Respons lama tidak boleh mengganti sesi baru. Saat pelepasan input bermasalah, tampilkan pemberitahuan pemulihan engine dan pertahankan jalan keluar.

**Pintasan.** Ambil kombinasi tombol dari pengaturan efektif. Hindari menganggap pintasan terdaftar hanya karena tersimpan. Bila `shortcut_failed` diterima, utamakan akses tray dan tampilkan instruksi sesuai peran. Perbarui pesan lama yang menyebut *Take control*. Jangan mengalihkan pintasan darurat menjadi tombol navigasi biasa.

### Kesiapan per perangkat

Pilih hambatan yang paling dekat dengan tugas pengguna. Sediakan detail untuk hambatan lain. *Connected* menyatakan koneksi. Gunakan *Try moving the pointer* untuk ajakan mencoba setelah pemeriksaan konfigurasi.

| Bukti | Keputusan tampilan |
|---|---|
| `pending_pair`, `connecting`, luring, lalu `online` | Bedakan menunggu konfirmasi, menyambung, terputus, dan terhubung. Jangan memakai izin atau kemampuan dari sesi lama untuk menyatakan komputer luring siap. |
| Input lokal memerlukan izin, peran pengendali mati atau izin kendali B belum diberikan | Arahkan ke panduan izin A, *Control other devices* di A, atau izin untuk A di B sesuai kekurangan. Jangan menghalangi fitur file semata-mata karena izin input kurang. |
| Kendali manual | Periksa peran `me.controller`, B online dan selesai pairing, `their_perms.control`, kemampuan yang diketahui, serta monitor B yang dikenali dan ditempatkan. [Router](../../src/router.rs) dapat memilih monitor tujuan yang valid meskipun tepi layar tidak bersentuhan. |
| Perpindahan lewat tepi | Periksa `layout.routes` dari monitor asal ke tujuan, sisi serta rentang perlintasannya. Hanya tampilkan *Move across the right edge of Display 1* untuk jalur langsung yang sesuai. Jika jalur parsial, tandai segmennya. Tawarkan *Arrange displays* jika terputus. |
| Berbagi satu pointer | *Share one pointer across devices* memerlukan dukungan perangkat, opsi aktif di komputer terkait, pairing antarkomputer dan izin kendali dua arah. Mode ini dapat bekerja tanpa peran pengendali klasik. Bila pemegang belum dilaporkan, arahkan untuk mengecek pasangan. Tampilkan *Waiting for a pointer holder* hingga ada kepastian. |
| Dukungan belum diuji secara fisik | Pertahankan penanda ringkas beserta penjelasan di detail. Bedakan batas pengujian dari kegagalan sesi nyata dan fitur yang tidak tersedia pada paket. |

### Menata layar

Gunakan [editor yang ada](../../desktop/ui/panels/layout.js). Peta ringkas membaca layout yang telah diterapkan. Editor memegang draf terpisah dengan *Show monitor numbers*, *Auto-arrange*, *Cancel* dan *Apply*. Jelaskan bahwa layar pada komputer yang sama bergerak sebagai satu kelompok sesuai geometri OS. Pertahankan langkah panah 10 piksel, Alt/Option + panah 1 piksel, Shift + panah 100 piksel. Tambahkan pemilihan kelompok lalu tombol arah dengan besar langkah yang sama untuk pengguna yang tidak dapat menyeret.

- Jika ada layar baru, tempatkan dalam daftar *Unplaced*. Jangan menyimpan susunan otomatis tanpa *Apply*. Saat terjadi tumpang tindih, jelaskan masalah dan pertahankan posisi valid terakhir.
- Hanya pratinjau dengan `req` terbaru boleh mengubah petunjuk. Saat menyimpan, gunakan `base` dan `base_detected`. Bila susunan lain masuk saat mengedit, pertahankan draf dan tawarkan muat ulang atau konfirmasi penggantian sesuai validasi editor. Jika monitor fisik berubah dan draf tidak cocok, minta muat ulang.
- Saat pengguna berpindah menu, simpan draf di memori jendela dan tandai perubahan belum diterapkan. Tampilkan *Layout applied on this computer* setelah berhasil. Jangan menyatakan semua komputer sudah menerima susunan tanpa konfirmasi.

## Menambah komputer

Tujuan alur adalah menyelesaikan satu tugas nyata secepat mungkin. Ikuti prinsip bantuan kontekstual dan penundaan pengaturan opsional dalam [Apple Human Interface Guidelines tentang onboarding](https://developer.apple.com/design/human-interface-guidelines/onboarding). Hindari tur wajib. Pengguna yang sudah punya pasangan dapat membuka panduan lagi dari *Add device* atau langkah perbaikan. Menutup bantuan tidak mencabut kepercayaan yang telah diberikan.

| Langkah | Di A sebagai pemrakarsa | Di B sebagai penerima |
|---|---|---|
| 1 · Temukan | Jika belum ada pasangan, tampilkan *Add your first device*. Tampilkan kandidat dan tombol *Pair* di samping nama. Jika kosong, tawarkan pencarian ulang, izin jaringan, alamat manual dan Tailscale. | Pilih *Allow pairing on this computer*. Bila listener mati, jelaskan cara menyalakannya. Bila terbuka, tampilkan sisa waktu, percobaan dan *Close pairing*. |
| 2 · Cocokkan | Pilih B. Tampilkan nama yang belum terverifikasi, kode enam digit berukuran besar, serta *Codes differ* untuk menolak. | Tampilkan kode milik percobaan yang sama untuk dicocokkan. Jika permintaan tidak dikenal, tolak. Detail identitas tetap dapat dibuka. |
| 3 · Pilih fungsi | Tanyakan tujuan dan tampilkan konsekuensi lokal sebelum konfirmasi. Contoh untuk kendali satu arah, *Use this keyboard and mouse to control MacBook*. | Tampilkan hak yang akan diberikan B, misalnya *Allow Mac mini to control this computer*. Pilihan B independen. |
| 4 · Konfirmasi | Tampilkan ringkasan akhir termasuk hak aktif yang tersembunyi di rincian. Tombol *Codes match · Pair* mengirim satu keputusan lengkap. | Konfirmasi di B juga diperlukan. Tampilkan *Waiting for Mac mini* hingga ada hasil. Jelaskan apa yang terjadi jika dialog ditutup. |
| 5 · Lengkapi yang perlu | Bila berhasil, periksa izin OS, peran, izin B dan susunan yang relevan. Sediakan *Finish later*. | Pandu izin yang diperlukan B. Jika persetujuan dua pihak belum cocok, sebut tindakan yang dibutuhkan di masing-masing komputer. |
| 6 · Coba | Tampilkan cara kembali terlebih dahulu. Minta pengguna menyeberangkan kursor ke B dan kembali. Jika hanya berbagi file atau teks, buka bagian Sharing yang dipilih. | Pengguna memeriksa di layar B. Minta konfirmasi hasil atau pilih *It didn't work*. Tidak ada pengetikan otomatis, penyalinan isi riil atau pengiriman file uji tanpa tindakan pengguna. |

**Persetujuan tetap satu transaksi per pihak.** Langkah 2–4 berlangsung dalam satu dialog. Mencocokkan kode secara visual mendahului pilihan izin. Tombol konfirmasi terakhir memanggil [pairing_confirm](../../desktop/src/cmd_pairing.rs) dengan `attempt`, `accept`, enam izin dan `make_controller`. Jangan memasangkan lebih dulu lalu diam-diam menambah hak. Gunakan pilihan yang ringkas karena [jendela masuk 60 detik dan batas tiga percobaan](../../src/pairing.rs) terpisah dari [tenggat dialog dan konfirmasi](../../src/engine/net.rs). Tampilkan hitung mundur hanya bila batas waktu tersedia dari engine.

### Cara menerjemahkan pilihan menjadi izin

Gunakan kelompok *Mouse and keyboard*, *Clipboard* dan *Files* dengan rincian arah. Tampilkan pilihan sederhana untuk penggunaan umum dan bagian *Customize permissions* untuk mengubah setiap izin. Jangan sembunyikan akses aktif dari ringkasan akhir. Kendali dua arah, Broadcast dan opsi lanjutan harus dapat diperiksa sebelum konfirmasi. Baris berikut menunjukkan **kebutuhan minimum** untuk pasangan baru. Pilihan dapat digabung dengan persetujuan eksplisit tiap pihak.

| Tujuan | Keputusan lokal A | Keputusan lokal B |
|---|---|---|
| Kendalikan B dari A | Aktifkan peran pengendali di A bila perlu | Beri `control` kepada A |
| Berbagi satu pointer | Beri `control` kepada B dan aktifkan mode bersama secara eksplisit di Settings | Beri `control` kepada A dan aktifkan mode yang sama |
| Salin teks A → B | Izinkan B membaca clipboard A, `clip_read` | Izinkan A menulis clipboard B, `clip_write` |
| Kirim file A → B melalui Sharing | Aktifkan `files_send` ke B | Aktifkan `files_receive` dari A |
| Broadcast A → B | Aktifkan peran pengendali. Pilih B saat memulai sesi. | Beri `control` dan `broadcast` kepada A |

Untuk arah balik, tukar A dan B. Dua arah memerlukan kedua set izin. Jalur *Files only* tidak menambah izin clipboard, kendali, Broadcast, peran pengendali, atau penerimaan file otomatis. Jalur clipboard teks tidak mengaktifkan hak file. Pada versi acuan, peran pengendali dapat tercentang otomatis di sisi pemrakarsa dan izin kendali tercentang di sisi penerima. Usulan ini mengganti centang awal tersebut dengan pilihan tujuan yang jelas pada pasangan baru. Saat memasangkan ulang, jangan menebak izin lama dari nama. Jika identitas belum dapat dicocokkan, arahkan pemulihan pasangan yang sudah ada ke detail perangkat dan jelaskan konsekuensi memasangkan ulang. `make_controller = false` tidak mematikan peran yang sudah aktif. Jelaskan dampak perubahan peran global terhadap pasangan lain.

### Jika proses terputus

- Ikat dialog, status menunggu dan hasil pada `attempt`. Kunci salinan persetujuan setelah dikirim. Pertahankan perlindungan klik saat kode diganti. Kode lama dan hasil lama tidak boleh menyetujui atau menutup permintaan baru. Escape sebelum mengirim berarti menolak. Setelah mengirim, Escape menutup tampilan sambil menunggu hasil.
- Bedakan penolakan, kedaluwarsa, jendela penerima tertutup, percobaan habis, kegagalan simpan dan koneksi terputus. Berikan satu tindakan berikutnya. Gunakan `pairing_result.peer` bila tersedia dan cocokkan ke snapshot. Jika identitas belum diketahui, tunggu pembaruan tanpa menebak dari nama. Tampilkan *Paired* dan *Connected* secara terpisah.
- Jika aplikasi ditutup atau dimulai ulang, bangun langkah yang tersisa dari profil dan status terkini. Jangan menyimpan kode, keputusan yang belum dikirim atau klaim bahwa percobaan fisik telah berhasil. Arahkan pengguna kembali ke perangkat atau pilihan fungsi yang perlu dilengkapi.

## Sharing

Tempatkan keputusan yang mendekati tenggat paling atas, lalu aksi kirim dan clipboard, transfer berjalan dan hasil terakhir. Jika tidak ada transfer, tampilkan pilihan penerima dan status clipboard tanpa kolom riwayat kosong yang besar. Tampilkan jumlah tindakan tertunda di navigasi meskipun halaman lain terbuka. Pertahankan hasil yang disediakan engine selama tersedia. Jangan membuat basis data riwayat baru.

### Clipboard

Gunakan tiga keterangan terpisah. Pertama, apakah sinkronisasi dijeda. Kedua, komputer mana yang memiliki izin untuk membaca atau menulis dan mana yang sedang tersambung. Ketiga, hasil operasi terakhir jika tersedia. Pembeda ini penting karena [teks baru dapat dibagikan ke beberapa komputer tanpa pengendali](../kontrak/perubahan-g0b.md#k-2-clipboard-without-a-hub-capsclip_mesh-bit-13).

| Kondisi di A | Contoh teks dan tindakan |
|---|---|
| Jeda aktif | *Sharing paused* dan *Resume sharing*. Jelaskan bahwa salinan yang dibuat saat jeda tidak otomatis terkirim setelah dilanjutkan. |
| Tidak ada komputer tersambung dengan izin yang cocok | *No connected device has permission to receive text*. Tawarkan *Review permissions* atau *Connect* sesuai penyebab. |
| A belum mengizinkan B membaca | *Allow MacBook to read this clipboard*. Arahkan ke pilihan `clip_read` untuk ID B di A. |
| B belum mengizinkan A menulis | *On MacBook, allow Mac mini to write to its clipboard*. Tampilkan langkah di B. A tidak dapat menyetujui untuk B. |
| Kedua izin kirim ada | *Allowed to receive text from this computer · MacBook*. Jika ada beberapa tujuan, tampilkan jumlah dan nama unik yang bisa dibuka. Tampilkan daftar terpisah untuk arah masuk. |
| Menunggu, gagal atau belum terkonfirmasi | Bedakan *Sending*, *Sharing failed* dan *Receipt not confirmed*. Tawarkan cara memeriksa tujuan. Jangan kirim ulang otomatis. |
| Hasil penerapan dilaporkan | Tampilkan *Ready to paste* sesuai status terakhir. Tambahkan asal atau tujuan hanya bila engine menyediakannya. |

Tentukan izin kirim teks ke B dari `my_perms.clip_read` dan `their_perms.clip_write`. Arah masuk memakai `their_perms.clip_read` dan `my_perms.clip_write`. Periksa sesi aktif, status pairing, ketersediaan fitur dan jenis data secara terpisah. Kumpulan izin ini tidak membuktikan bahwa setiap komputer menerima teks. Pada peer versi lama, periksa kompatibilitas. Hindari saran umum untuk mengaktifkan peran pengendali pada semua penolakan. Perbarui [pesan lama di engine](../../src/engine/sharing/clip.rs) agar menunjuk izin dan kompatibilitas yang perlu dicek.

**Jelaskan cakupan sebelum memberi izin.** Teks baru dapat dibagikan otomatis ke beberapa peer yang memenuhi syarat, terlepas dari letak pointer. Tombol *Send to MacBook* meminta satu pengiriman eksplisit. Tombol tersebut tidak menarik kembali salinan yang sudah dibagikan. Isi yang telah ada saat aplikasi dimulai atau disalin ketika jeda hanya dapat dikirim eksplisit ke tujuan yang dipilih hingga ada salinan baru. File dan folder tidak mengikuti penyebaran teks ke semua peer. File clipboard memerlukan izin file tambahan dan dapat mengikuti fokus pengendali atau dikirim eksplisit. Pertahankan batas ukuran dan perlindungan konten tersembunyi di [panduan clipboard](../troubleshooting.md#clipboard-sharing).

### File dan notifikasi

1. Pilih tujuan berdasarkan ID, lalu pilih atau seret file ke jendela untuk ditinjau. Tampilkan penerima, pembeda nama dan folder tujuan yang dilaporkan. Jangan mengirim pada saat file dijatuhkan. Jika tujuan menghilang, tahan pengiriman dan minta pilihan baru. Gunakan satu tujuan ketika ID yang sama ada di koneksi langsung dan daftar perantara.
2. Bedakan antrean, persiapan, menunggu jawaban, berlangsung, selesai, dibatalkan, gagal dan kedaluwarsa. Jangan menyamakan progres 100% dengan file tersimpan. Pertahankan `answer_in_ms` yang dihitung engine dan urutan berdasarkan sisa waktu. Hasil parsial menyebut entri yang benar-benar tersimpan. Tawarkan *Show files* hanya jika `can_reveal` sah.
3. Untuk konflik, pertahankan isi edit, seleksi teks dan keputusan yang sudah sah saat progres berubah. Nama yang diubah lagi membatalkan keputusan lama. Tampilkan sisa waktu dan apakah masih ada baris yang memerlukan keputusan.
4. [Notifikasi sistem](../../desktop/src/runtime.rs) membuka tawaran yang dimaksud melalui `tetituts://open-transfers` dan ID `offer`. Jika sudah selesai, beri tahu pengguna. Jangan mengalihkan persetujuan ke tawaran lain. Selama dialog pairing, pertahankan dialog dan antrekan tautan tindakan. Saat kembali, periksa ulang target dan tenggat. Hindari isi clipboard, nama dan jalur file dalam notifikasi sistem.

## Broadcast dan Settings

**Broadcast.** Pertahankan panel tersendiri karena satu aksi dapat memengaruhi beberapa komputer. Sebelum mulai, tampilkan jenis input, nama unik, nomor monitor dan jumlah tujuan yang dipilih. Satu tombol seperti *Start keyboard broadcast to 2 devices* cukup untuk memulai setelah peninjauan. Jika izin, koneksi atau monitor berubah sebelum aktivasi, minta koreksi dan jangan mengurangi daftar diam-diam. Sesudah permintaan, tampilkan jumlah yang benar-benar aktif dari `focus.members`. Jika hanya sebagian yang menerima, sebutkan yang aktif dan jelaskan yang gagal sejauh ada data. Tawarkan *Stop Broadcast* di semua halaman dan padanannya di tray. Jangan memulai ulang secara otomatis.

**Settings.** Pertahankan satu pemilik untuk setiap pengaturan. Bedakan perubahan yang berlaku langsung, misalnya izin per perangkat, dari formulir yang membutuhkan *Save* atau mulai ulang. Peringatkan tentang draf yang belum disimpan saat pengguna kembali. Gabungkan perubahan hanya untuk bidang yang disentuh dan hormati `settings_rev`. Perilaku yang dituju mengikuti [settings.js](../../desktop/ui/panels/settings.js) dan [pemeriksaan pembaruan](../../desktop/src/cmd_update.rs).

| Bagian | Isi |
|---|---|
| This computer | Nama lokal, mulai saat masuk, penjelasan bahwa menutup jendela mempertahankan sesi, serta cara membuka kembali atau memilih *Quit*. |
| Mouse and keyboard | Bedakan *Control other devices* dari *Share one pointer across devices*. Jelaskan persyaratan di komputer lain, validasi pintasan kembali dan beri jalan keluar jika terjadi konflik. |
| System permissions | Di Mac, kelompokkan Accessibility dan izin mengirim input secara visual dengan status teknis terpisah. Tampilkan Input Monitoring dan Local Network saat relevan. Gunakan [pemeriksaan OS](../../platform/macos/src/permissions.rs) setelah kembali dari System Settings. Sediakan *Recheck*, *Show app in Finder* dan *Restart app* saat diperlukan. Jangan menganggap pembukaan pengaturan sebagai persetujuan. |
| Network | Status listener yang sebenarnya, port, alamat, uji koneksi dan Tailscale. Jika alamat tidak ditemukan, pertahankan jalur manual. Tampilkan perbedaan antara nilai yang tersimpan dan port yang benar-benar aktif. Bila hasil diagnosis memuat kode, pesan dan saran terpisah, gunakan bidang tersebut. Pertahankan dukungan untuk hasil lama yang hanya memuat `detail`. |
| Incoming files | Folder tujuan dan persetujuan otomatis. Tampilkan risiko menerima tanpa konfirmasi sebelum aktivasi. |
| Updates dan Advanced | Versi, ketersediaan pembaruan, alasan sesi sibuk dan opsi eksperimental. Jika shared pointer menghalangi pembaruan, jelaskan cara menonaktifkan mode. Membawa pointer pulang saja tidak mengakhiri sesi. |

Gunakan [kemampuan paket dan platform](../../desktop/ui/lib/support.js). Di Windows hindari petunjuk izin macOS. Di Linux jaga akses untuk mematikan opsi lama yang sudah aktif. Jangan meminta Bluetooth jika fitur tidak tersedia, atau menjanjikan dukungan shared pointer di Linux. Jangan membuka tautan ke subhalaman izin yang kosong.

### Rute dan fokus

Pertahankan argumen rute [yang sudah dipakai](../../desktop/ui/app.js) selama transisi. Nama baru di bawah adalah usulan internal. Seleksi perangkat dan tawaran tetap berdasarkan ID stabil. Jika objek hilang, kembalikan fokus ke judul daftar atau tindakan yang masih sah.

| Pemicu | Tujuan | Fokus |
|---|---|---|
| Menu Workspace, pemilih Home/Devices atau rincian dari peta | Home saat masuk biasa, daftar Devices saat memilih rincian. Pertahankan ID pilihan dan draf editor. | Tombol pemilih atau judul perangkat yang sesuai. Saat kembali, pulihkan fokus dan posisi gulir. |
| `connect` dengan `manual` | Network atau sublangkah Add device sesuai pemanggil | Kolom alamat |
| `devices` dengan `filesFor` atau usulan `clipboardFor` dan arah | Workspace → Devices → izin perangkat | Izin yang dituju atau petunjuk di komputer lain |
| `layout` atau *Arrange displays* | Workspace → editor | Kelompok layar yang dimaksud atau tindakan penempatan |
| `transfer` dengan `offer` atau `review` | Sharing | Tawaran terkait, masukan konflik atau ringkasan kiriman |
| `onboarding` atau pemberitahuan `capture_berhenti` | Settings → System permissions atau bantuan yang relevan | Izin yang memerlukan tindakan |
| `settings` dengan `update` atau galat listener | Settings → Updates atau Network | Bagian pembaruan atau tindakan perbaikan port |
| `pairing_prompt` saat berada di halaman lain | Dialog pairing di Workspace | Judul dan kode, lalu kembalikan ke pemicu jika masih ada atau ke langkah lanjutan jika berhasil |

## Batas informasi

| Dapat diturunkan sekarang | Memerlukan bukti tambahan |
|---|---|
| Komputer pengendali, pemegang pointer yang dilaporkan, daftar penerima Broadcast, jalur dari susunan aktif | Posisi kursor per piksel, monitor pemegang yang pasti, status izin OS lawan dan bukti ketikan diterima tidak tersedia dari snapshot umum. Jangan tampilkan klaim tersebut. |
| Izin kirim dan terima, jeda, status terakhir, asal dan penerima opsional dalam [ClipboardView](../../src/engine/api.rs) | Daftar persis calon penerima otomatis perlu memperhitungkan [kemampuan sesi yang dinegosiasikan](../../src/engine/sharing.rs) dan [aturan distribusi](../../src/clip_sync.rs). Status global tidak memberi bukti penerimaan per komputer. |
| Status listener, setelan pintasan dan notifikasi masalah | Indikator permanen registrasi pintasan atau pemulihan input memerlukan sinyal tersendiri bila belum ada. Jangan menganggap ketiadaan galat sebagai bukti keberhasilan. |

**Pilihan teknis untuk P6.** Gunakan daftar izin sebagai cakupan dasar. Jika peserta masih salah memahami jangkauan otomatis, tambahkan bidang IPC opsional yang dihitung engine dari aturan yang sama dengan pengiriman, misalnya `automatic_text_peers` berisi ID calon penerima langsung. Bedakan data tidak tersedia dari daftar kosong. Perbarui saat sesi, kemampuan, izin, jeda atau peran berubah. Sertakan contoh data lama dan baru, tes serialisasi, serta pembaruan [kontrak](../kontrak/perubahan-g0b.md). Batasi teks UI pada kemampuan menerima salinan baru. Bukti penerimaan per tujuan akan memerlukan mekanisme tersendiri dan berada di luar rencana ini.
