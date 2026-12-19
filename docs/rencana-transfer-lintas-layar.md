# Rencana transfer file lintas layar Tetituts

**Tujuan utama** — Menyalin file langsung dari Explorer ke Finder atau sebaliknya dalam satu gerakan. File asal tetap di komputer pengirim.

## Versi uji Windows dan macOS

1. Gunakan versi uji yang sama di kedua komputer dan hubungkan secara langsung. Di komputer pengirim, buka **Workspace → Arrange displays**, tempelkan layar tujuan pada sisi yang sesuai, lalu klik **Apply**.
2. Di masing-masing komputer, buka **Workspace → Devices → Permissions and settings** untuk perangkat pasangannya. Izinkan pengiriman di A dan penerimaan di B. Izin Tetituts untuk kendali jarak jauh tidak diperlukan.
3. Di **Quick file transfers**, aktifkan **Drag files across screens to …** di A dan **Let … drop files into open folders** di B. Untuk kedua arah, aktifkan keduanya di kedua komputer beserta izin kirim dan terima. Di Windows, mode ini mematikan pengiriman instan di tepi untuk arah yang sama.
4. Di Mac, periksa **Settings → System permissions**. **Accessibility** diperlukan untuk memeriksa folder Finder dan **Input Monitoring** untuk mengikuti gerakan seret dari Finder. Jika Accessibility tidak menyediakan lokasi folder, **Automation → Tetituts → Finder** memungkinkan pembacaan lokasi berdasarkan ID jendela Finder di titik lepas. Jika ID ambigu atau lokasi berubah, kiriman dibatalkan. Buka ulang aplikasi jika macOS memintanya.
5. Buka folder lokal di B. Gunakan mouse lokal atau pointer bersama untuk menyeret file dari A melewati batas sambil menahan tombol kiri. Lanjutkan gerakan dengan mouse yang sama meskipun kursor asli berhenti di tepi A. Ikuti penunjuk **+ Copy** di B, lalu lepas di ruang kosong dalam folder tujuan. Tekan **Esc** sebelum melepas untuk membatalkan.
6. Di B, periksa nama folder dan pilih **Accept**. Penerimaan otomatis bersifat opsional dan juga mencakup kiriman manual langsung dari perangkat itu. Periksa pengaturan penerimaan otomatis global dan lihat progres serta konflik nama di **Sharing**.

Penunjuk khusus ini bekerja di satu layar tujuan yang berbatasan langsung. Tampilkan jendela tujuan di depan sebelum mulai menyeret. Tulisan **+ Copy** juga dapat terlihat di atas aplikasi lain. Titik lepas ditentukan oleh ujung panah. Jika jendela lain menutupi Finder atau Explorer, kiriman dibatalkan. Hindari pintasan, paket aplikasi, folder virtual, jaringan, dan panel samping. Lokasi yang tidak dikenali membatalkan kiriman tanpa memakai folder unduhan bawaan.

Jika koneksi putus saat file sedang disalin, biarkan kedua aplikasi tetap terbuka dan sambungkan kembali sebelum masa tunggu habis (bawaan 120 detik). Tetituts melanjutkan penyalinan dari data yang sudah diterima di folder pilihan. Jika file sudah tersimpan, pengirim meminta hasilnya lagi. Periksa **Sharing** sebelum mengulangi gerakan agar tidak mengirim salinan kedua. Jika koneksi putus sebelum penerima menyetujui tawaran, ulangi gerakan setelah tersambung kembali.

### Cara kerja dan cakupan pengujian

[Adaptor Windows](../platform/windows/src/edge_drop.rs) menangkap pilihan Explorer dan mengikuti gerakan mouse. [Penghubung desktop](../desktop/src/edge_send/across.rs) meneruskan posisi relatif ke monitor tetangga. [Adaptor tujuan](../platform/windows/src/folder_drop.rs) memeriksa jendela Shell dan objek pada titik lepas. [Adaptor Mac](../platform/macos/src/edge_drop/native.rs) menerima drag file dari Finder. [Pemeriksaan Finder](../platform/macos/src/folder_drop/finder.rs) mencari folder berdasarkan titik lepas menggunakan Accessibility. Jalur folder tetap di B. [Mesin](../src/engine/folder_drag.rs) memeriksa izin, sesi, batas waktu, dan ID gerakan. Tawaran langsung dengan tujuan `Purpose::Drag` memerlukan persetujuan folder sekali pakai untuk pasangan dan sesi tersebut. Kemampuan ini memakai `FOLDER_DRAG` terpisah dari eksperimen seret native di bawah.

Uji otomatis mencakup simulasi OLE, koordinat Retina, pembatalan dan dua mesin Tetituts dengan identitas OS Windows dan macOS dalam kedua arah. Pada uji fisik Windows 11 → macOS lewat Tailscale, trackpad Mac menggerakkan penunjuk bersama dari Explorer ke folder Finder yang terlihat. Berkas tiba dengan SHA-256 yang sama. Saat aplikasi lain menutupi Finder, kiriman dibatalkan. Arah sebaliknya, beberapa tab, dan variasi skala layar masih perlu diuji secara fisik. Kecepatan 100× belum diukur.

## Mode kirim saat menyentuh tepi

Gunakan mode ini untuk mengirim langsung ke folder penerimaan B. Pengaturan berlaku untuk semua segmen yang berbatasan dengan PC tersebut.

1. Di PC A, buka **Workspace → Arrange displays**, tempatkan layar B menempel di sisi yang sesuai, lalu klik **Apply**.
2. Di **Workspace → Devices**, buka **Permissions and settings** untuk B. Izinkan A mengirim file. Di B, izinkan penerimaan dari A. Kedua PC harus terhubung langsung.
3. Di A, aktifkan **Quick file transfers → Send files at the screen edge to …**. Periksa petunjuk sisi layar dan tujuan. Opsi drag di menu eksperimen tidak diperlukan.
4. Di Explorer, seret file lokal ke garis tipis di tepi yang mengarah ke B. Permintaan dimulai begitu menyentuh garis. Lepaskan mouse di sana. Gunakan **Sharing** untuk melihat progres atau membatalkan.
5. Di B, klik **Accept**. Jika kedua komputer milik sendiri, opsi **Automatically accept direct file transfers from …** untuk A juga mencakup kiriman manual langsung dari A. Opsi global di Settings tetap berlaku jika sudah aktif.

### Hasil pengujian lokal

- Pada Windows, pengujian COM memakai objek data asli dari Shell dan simulasi tombol tertahan. Permintaan dibuat satu kali pada saat objek memasuki area penerima. Pelepasan berikutnya tidak mengirim ulang. Permintaan yang hanya mengizinkan pemindahan ditolak.
- Dua mesin Tetituts pada satu PC berhasil mentransfer satu folder Unicode, subfolder kosong, dan satu file lain sekaligus dengan izin satu arah khusus file. Isi file diterima utuh. Skenario lain mencakup penolakan penerima, perubahan tata letak, pencabutan izin, dan kiriman melalui perantara.
- Pengujian terpisah pada jalur transfer biasa memverifikasi kecocokan hash file 1 GiB. Uji tersebut tidak mengukur kecepatan gerakan di tepi layar.
- Interaksi Explorer dengan mouse fisik pada dua PC, waktu respons, dan faktor percepatan 100× belum diukur.

### Verifikasi pada dua PC

- Mulai dengan satu file kecil. Ulangi dengan pilihan beberapa file serta folder bernama Unicode. Periksa isi, lokasi, struktur direktori dan file asli. Uji dari jendela yang diminimalkan dan dari tray.
- Seret sepanjang tepi sambil menahan tombol, lalu lepaskan. Pastikan hanya ada satu tawaran. Sentuh bagian kosong, pojok, dan sisi yang menuju PC dengan izin nonaktif. Tidak boleh muncul tawaran.
- Ulangi dengan penerimaan otomatis khusus A. Coba kiriman dari perangkat ketiga melalui A. Penerimaan otomatis khusus A tidak boleh menyetujui kiriman perantara.
- Uji saat koneksi putus, izin berubah, atau susunan layar diganti. Pastikan tawaran lama tidak berpindah ke PC lain. Ulangi dengan beberapa monitor dan DPI berbeda.

## Perilaku yang direncanakan

Di **Workspace → Arrange displays**, gunakan susunan layar yang sudah ada. Klik batas A → B sekali untuk memilih perilaku. Tampilkan nama PC, arah panah, folder penerimaan dan status izin. Pengaturan berlaku per arah. Pilihan berikut saling eksklusif pada satu batas.

| Mode usulan | Saat mencapai tepi | Kapan file disimpan |
|---|---|---|
| **Seret lintas layar** | Ikon file ikut berpindah ke layar B selama mouse ditahan. | Setelah pengguna melepas di folder yang menerima file dan transfer terverifikasi. |
| **Kirim saat menyentuh tepi** | Mulai satu pengiriman ke B saat file menyentuh segmen aktif, tanpa menunggu mouse dilepas. Tampilkan “Mengirim 3 file ke Laptop · Unduhan” dan tombol **Batal**. | Di folder penerimaan B setelah persetujuan dan verifikasi. |
| **Nonaktif** | Perilaku mouse biasa tetap berlaku. | Kiriman manual tetap tersedia. |

Untuk dua PC milik sendiri, B dapat mengizinkan **Terima otomatis dari A ke folder ini** sekali saja. Tanpa izin ini, A tetap langsung mengajukan kiriman dan B mendapat pilihan Terima atau Tolak. Pertahankan preferensi lama pengguna, jelaskan cakupan izin global yang sudah ada, dan jangan mengaktifkannya otomatis. Pencabutan izin berlaku segera.

Saat mendekati batas, tampilkan nama PC tujuan sebelum pemicu aktif jika waktu memungkinkan. Pengguna yang sering menyentuh tepi tanpa sengaja dapat memilih waktu tahan 300 mdtk. Mode instan menggunakan 0 mdtk. **Jangan mengalihkan seret lintas layar yang gagal menjadi pengiriman otomatis.** Tawarkan mode tepi untuk percobaan berikutnya.

## Temuan sebelum implementasi

Keluhan awalnya file sudah muncul, tetapi tujuan atau pengiriman gagal. Penyebab pada kedua PC pengguna belum dapat dipastikan. Ada tiga titik yang dapat dibedakan.

1. **Pemilihan tujuan.** Dalam simulasi Home, file muncul tanpa PC terpilih ketika penargetan eksperimental mati atau posisi lepas meleset. Di Sharing, jika A dipilih sebelum ada file dan posisi lepas ke B tidak dikenali, tombol bisa tetap bertuliskan “Send files to A”. Simulasi tidak mengirim file. Lihat [dropAt, stage dan sendFiles](../desktop/ui/panels/transfer.js).
2. **Pengiriman.** Izin kirim dan terima, koneksi, pilihan file lokal, rute, sesi perantara dan folder dapat berubah. [Pemeriksaan penerima](../desktop/ui/lib/sharing.js), [izin file lokal](../desktop/src/app_rt.rs) dan [pemeriksaan rute](../src/engine/hooks.rs) bekerja pada tahap berbeda. Balasan berupa ID tawaran belum membuktikan file tersimpan.
3. **Lintas layar.** [Implementasi Windows](../platform/windows/src/drag.rs) memulai seret lokal dari file yang sudah disimpan. [Router](../src/router.rs) menjaga perpindahan saat tombol ditahan. [Mesin transfer](../src/engine/sharing/xfer.rs) semula menolak `Purpose::Drag`. Mengaktifkan opsi eksperimental belum menyediakan satu gerakan lintas PC.

## Urutan pekerjaan

### 1. Perbaiki tujuan dan buktikan kemampuan Explorer

- Reproduksi dengan dua PC dan satu file lokal kecil. Catat tahap terakhir yang berhasil dari deteksi file, pemilihan PC, validasi, pembuatan tawaran, persetujuan, pengiriman, verifikasi hingga penyimpanan. Hubungkan kejadian dengan ID tindakan dan ID tawaran. Hindari nama dan jalur lengkap dalam log diagnostik.
- Saat drop baru tidak mengenai tujuan yang sah, hapus tujuan lama dan simpan daftar file. Jika ada satu PC yang memenuhi syarat, tampilkan tombol **Kirim ke Laptop**. Jika ada beberapa, tampilkan tombol bernama untuk setiap PC beserta pembeda nama ganda. Satu klik memilih sekaligus mengonfirmasi tujuan yang terlihat. Drop biasa di dalam aplikasi tetap memerlukan tindakan kirim eksplisit.
- Tampilkan alasan di tempat pengguna menjatuhkan file. Misalnya **Laptop belum mengizinkan penerimaan** atau **Folder Laptop berubah ke Unduhan**. Berikan tindakan spesifik untuk menyambungkan ulang, memperbaiki izin atau menyetujui tujuan baru. Pertahankan pilihan yang masih sah. Jika hak baca kedaluwarsa atau file berubah, minta pilih ulang. Saat jawaban hilang, cocokkan status tawaran sebelum mencoba lagi.
- Uji [prototipe Explorer](../platform/windows/examples/drag_probe.rs) dengan mouse fisik. Pastikan daftar file lokal dan folder dapat dibaca ketika tombol masih ditekan. Uji juga apakah seret di A dapat diakhiri tanpa memindahkan file, memicu drop lokal kedua atau meninggalkan tombol tertahan. Jika hanya pelepasan yang andal, beri label **Lepas di tepi untuk mengirim** sampai pemicu sentuh terbukti.

**Syarat selesai** — Tujuan lama tidak pernah terbawa setelah drop meleset. Kegagalan dapat ditelusuri ke satu tahap. Hasil eksperimen Explorer dicatat terpisah dari simulasi antarmuka.

### 2. Kirim saat menyentuh tepi

- Gunakan segmen [DirectedEdge](../src/layout.rs) dari tata letak aktif. Cocokkan monitor asal, sisi, posisi sepanjang sisi dan ID PC tetangga. Abaikan sisi kosong, celah, layar lain pada PC yang sama dan pertemuan sudut yang ambigu. Jangan memilih berdasarkan PC terakhir atau posisi fokus.
- Pada Windows, uji zona OLE `IDropTarget` pada segmen aktif dengan dukungan skala DPI campuran. Pastikan klik biasa, taskbar, perpindahan kursor dan seret jendela tetap normal. Terima hanya pilihan file lokal yang sah dari operasi seret dengan tombol fisik. Abaikan teks, tautan dan format yang belum didukung.
- Saat pemicu tercapai, kunci satu ID gerakan ke satu PC, versi tata letak, koneksi langsung, izin dan identitas folder penerimaan. Validasi ulang saat mesin menerima permintaan. Jika informasi tujuan berubah, hentikan dan jelaskan. Perangkat lama yang tidak dapat memastikan tujuan tetap memakai konfirmasi manual.
- Gunakan jalur transfer file biasa dengan sumber pilihan yang disahkan oleh kode native. Jalankan pemindaian, perhitungan hash dan jaringan di luar callback mouse. Cegah tawaran kedua akibat gerakan bolak-balik, pengulangan event atau pelepasan setelah pemicu. Setelah aktif, akhiri seret sumber dengan aman. Tombol **Batal** menghentikan pekerjaan yang belum selesai. Beri tahu jika sebagian file sudah tersimpan.
- Perlihatkan status menyiapkan, menunggu B, mengirim dan tersimpan. Setelah selesai, beri tindakan **Buka folder** pada B. Jika koneksi putus, gunakan mekanisme lanjutkan transfer langsung yang sudah ada selama masih sah. Jangan mengirim ulang otomatis ketika hasil belum jelas.

**Syarat selesai** — Pada pasangan yang sudah dikonfigurasi untuk penerimaan otomatis, satu gerakan dari Explorer memulai tepat satu transfer tanpa jendela Tetituts terbuka, tanpa klik tambahan, dan tanpa pemberian izin kendali keyboard hanya untuk mengirim file.

### 3. Eksperimen lanjutan untuk seret native Windows

1. **Buktikan sisi penerima.** Uji Explorer sebagai target dengan `DoDragDrop`, `FileGroupDescriptorW` dan `FileContents` melalui `IStream`. Buktikan bahwa mouse tetap terasa tersambung, posisi masuk cocok dengan tepi, dan pelepasan ke dua subfolder berbeda menghasilkan file di folder yang dipilih. Uji folder bertingkat dan file besar secara terpisah. Ikuti [catatan eksperimen Windows](spike-drag-windows.md).
2. **Hubungkan sesi.** Negosiasikan `DRAG_SOURCE` dan `DRAG_TARGET` hanya untuk arah yang didukung. Sumber memulai sesi setelah gerakan file lokal terbukti dan izin kendali serta transfer sesuai. B mengonfirmasi kesiapan sebelum kursor berpindah. Batasi pengecualian tombol tertahan pada sesi terverifikasi itu saja. Jangan membuka penerimaan `Purpose::Drag` secara umum.
3. **Simpan sesuai pelepasan.** Sistem operasi B menentukan folder dari tindakan lokal pengguna. A tidak menentukan jalur tulis di B. Gunakan penyimpanan sementara privat dan verifikasi integritas sebelum hasil akhir terlihat. Uji apakah mekanisme file virtual Explorer memenuhi jaminan ini. Jika tidak, pertahankan mode tepi dan tunda dukungan arah tersebut. Jangan menimpa file diam-diam.
4. **Pulihkan kendali.** Escape sebelum pelepasan, drop di area kosong, koneksi putus, pergantian tata letak atau pencabutan izin harus mengakhiri sesi pada kedua sisi. Bersihkan data sementara, lepaskan tombol dan pulihkan kursor. Sesudah pelepasan yang sah, tampilkan hasil transfer atau kegagalan sesuai jumlah yang benar-benar tersimpan.

**Syarat selesai** — Uji dua arah dengan mouse fisik. Jalankan sekurangnya 10 pengulangan per skenario sesuai [GF-DRAG](gerbang/GF-DRAG.md). Bukti Windows → Windows dicatat sendiri. Persyaratan rilis lintas sistem operasi tetap memerlukan arah lintas OS yang lulus.

## Mengukur target 100×

Ukur waktu yang dihabiskan pengguna dan waktu sampai file tersimpan secara terpisah. Gunakan dua PC, tata letak, jaringan, kebijakan penerimaan, posisi awal kursor dan kumpulan file yang sama. Mulai dari file yang sudah dipilih di Explorer, Tetituts berjalan di latar belakang, kedua PC terhubung. Pisahkan konfigurasi awal dari transfer harian.

- **Waktu interaksi** dihitung sejak tindakan pertama untuk mengirim sampai tindakan terakhir yang diperlukan dari pengguna. Catat pula waktu hingga mesin menerima permintaan. Bandingkan alur Send files saat ini dengan setiap mode baru, 30 kali per skenario dalam urutan bergantian. Hitung percepatan dari median waktu lama dibagi median waktu baru. Hanya nyatakan 100× jika rasionya mencapai 100 pada pekerjaan yang setara. Laporkan kegagalan terpisah dan jangan menghitung pengiriman gagal sebagai keberhasilan cepat.
- **Sasaran penggunaan harian** adalah satu gerakan, nol klik tambahan pada pasangan yang telah menyetujui penerimaan otomatis dan nol perpindahan ke jendela Tetituts. Target p95 dari sentuhan tepi hingga indikator lokal muncul ≤ 100 ms pada mode instan. Ukur waktu hingga byte pertama dan hingga file tersimpan secara terpisah.
- **Kecepatan data** diuji dengan satu file kecil, 1.000 file kecil dalam folder bertingkat, dan satu file 1 GiB melalui LAN kabel lalu Wi-Fi. Catat durasi pemindaian, hash, persetujuan, pengiriman dan penyimpanan, serta laju MiB/detik. Optimalkan tahap yang terbukti paling lambat. Pertahankan verifikasi dan batas [GF-PERF](gerbang/GF-PERF.md) untuk respons input saat transfer besar.
- **Keandalan** diuji dengan sedikitnya 100 kiriman rutin per arah pada dua PC fisik. Target awal minimal 99 berhasil dari 100, dengan nol salah tujuan, nol duplikat, nol perubahan file sumber dan nol keberhasilan palsu. Satu kesalahan tujuan atau kehilangan data menghentikan peluncuran mode terkait.

Sertakan dua PC bernama sama, tiga PC dengan tepi terbagi, skala 100–200%, perubahan monitor, mouse biasa dan pointer bersama, nama Unicode, folder kosong, nama bentrok, disk penuh, izin dicabut dan pemutusan jaringan. Bandingkan isi dan struktur hasil dengan sumber. Uji bahwa menonaktifkan fitur mengembalikan perilaku sebelumnya.

## Bukti sebelum implementasi

Pada revisi `00100cc`, 141 pengujian antarmuka Home, transfer dan model transfer lulus. Simulasi tambahan memperlihatkan kondisi tujuan kosong dan tujuan lama yang dijelaskan di atas. Pengujian tersebut memakai antarmuka simulasi. Belum ada pengukuran percepatan atau pengujian gerakan fisik lintas dua PC untuk rencana ini.
