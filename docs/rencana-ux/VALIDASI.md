# Validasi UI dan UX serta keputusan rilis

[Rencana implementasi UI dan UX](README.md) · [Mockup gabungan](mockup-ui-ux.html) · [Perilaku yang dituju](ALUR.md)

Ada tiga pertanyaan yang perlu dijawab secara terpisah. Apakah tindakan antarmuka memanggil perintah yang benar? Apakah pengguna memahami akibatnya? Apakah input atau berkas benar-benar sampai ke komputer tujuan? Tes otomatis, uji pengguna dan uji perangkat memberikan bukti untuk masing-masing pertanyaan.

[Pemeriksaan implementasi](#pemeriksaan-implementasi) · [Kondisi awal](#kondisi-awal) · [Matriks penerimaan](#matriks-penerimaan) · [Regresi visual](#regresi-visual) · [Uji pengguna](#uji-pengguna) · [Aksesibilitas](#pemeriksaan-aksesibilitas) · [Pengujian otomatis](#pengujian-otomatis) · [Uji perangkat](#uji-perangkat-dan-pemulihan)

## Pemeriksaan implementasi

Pada 13 Desember 2026 di macOS, `HEAD` dan `origin/main` sama-sama menunjuk `d95dc03`. Hasil berikut mencakup perubahan lokal UI/UX di atas revisi tersebut. Sebelum perubahan, 458 tes UI lulus.

| Pemeriksaan | Hasil | Cakupan |
|---|---|---|
| Node | 490 lulus | Termasuk [Home](../../desktop/ui-tests/home.test.mjs), [peran dan penerima](../../desktop/ui-tests/session.test.mjs), pairing, pengaturan, tata letak, clipboard, transfer, Broadcast dan respons yang terlambat. |
| WKWebView | 8 dari 8 kombinasi lulus | Empat menu, delapan panel, navigasi pada jendela sempit, fokus, lebar konten, pengguliran dan pemisahan pilihan komputer dari tujuan input. |
| Tauri dengan `dev-hooks` | 32 tindakan lulus, tanpa galat konsol | [Uji mandiri WebView](../../desktop/ui/selftest.js) pada build desktop dengan IPC simulasi. |
| Rust desktop | 141 lulus, 1 diabaikan | Termasuk perintah tray dan kemampuan build standar. Uji serah terima installer bertanda tangan memerlukan paket QA dan kunci sementara. |
| Rust di akar repo | 1.172 lulus, 1 diabaikan | Semua target pengujian pada host ini. Uji transfer 1 GiB disediakan khusus untuk konduktor. |

**Bukti tampilan Home** — [Pengujian WebKit](../../desktop/ui-tests/webkit.swift) memuat aset aplikasi dari direktori UI. Nama, status serta susunan komputer berasal dari data sintetis. Dalam contoh ini, komputer lokal mengendalikan Office PC. Saat ruang sangat sempit, daftar perangkat menggantikan ilustrasi.

| Jendela | Terang 100% | Gelap 100% | Terang 200% | Gelap 200% |
|---|---|---|---|---|
| 1140 × 800 | [PNG](bukti/implementasi/1140x800-1x-light.png) | [PNG](bukti/implementasi/1140x800-1x-dark.png) | [PNG](bukti/implementasi/1140x800-2x-light.png) | [PNG](bukti/implementasi/1140x800-2x-dark.png) |
| 520 × 560 | [PNG](bukti/implementasi/520x560-1x-light.png) | [PNG](bukti/implementasi/520x560-1x-dark.png) | [PNG](bukti/implementasi/520x560-2x-light.png) | [PNG](bukti/implementasi/520x560-2x-dark.png) |

**Batas validasi** — Lanjutkan ke pilot terisolasi sebelum rilis. Skenario V1–V5 baru tercakup sebagian. U1–U6, pembaca layar, izin macOS, paket Windows dan Linux, perpindahan input fisik dua arah, tujuan aktual clipboard dan file, serta pemulihan versi masih perlu dibuktikan. Pengujian ini tidak mengubah status dukungan platform.

## Kondisi awal

Pada 13 Desember 2026 di macOS, revisi `92f7291`, **457 dari 457 tes Node** dan **8 dari 8 kombinasi WebKit** lulus. Kombinasi tersebut mencakup 520 × 560 dan 1140 × 800, terang dan gelap, 100% dan 200%. Pemeriksaan WebKit saat ini menguji pembukaan panel, ruang isi, lebar dan fokus awal. Hasil ini menjadi acuan regresi. Pengujian manusia, pembaca layar, paket Windows dan perpindahan input fisik masih memerlukan pengukuran tersendiri.

**Catatan reproduksi WebKit.** Delapan kombinasi lulus di direktori proyek dan pada salinan bersih revisi acuan di bawah direktori pengguna. Saat salinan sumber berada di direktori sementara macOS, [pemuat aset uji](../../desktop/ui-tests/webkit.swift) membandingkan awalan `/private/var` dengan `/var` setelah normalisasi dan menolak halaman. Pengulangan itu dihentikan setelah penyebab layar kosong teridentifikasi. Jalankan dari akar proyek, dengan hanya hasil uji di direktori sementara. Saat memperbarui pengujian pada P3, normalisasikan kedua jalur secara konsisten dan uji bahwa akses di luar direktori UI tetap ditolak.

### Pemeriksaan prototipe gabungan

Pada 13 Desember 2026, HTML gabungan dijalankan secara lokal di WKWebView macOS tanpa profil persisten. Setiap lebar menjalankan rangkaian 72 klik sintetis dengan 24 pemeriksaan perilaku. Seluruh pemeriksaan lulus di lebar 320, 360, 390, 520, 586, 685, 728, 801, 880 dan 1140 piksel CSS. Pemeriksaan lebar konten mendeteksi navigasi yang melampaui ruangnya pada 586 dan 685 piksel. Setelah jaraknya disesuaikan, pengulangan tidak mendeteksi luapan horizontal lebih dari dua piksel pada navigasi, bilah sesi, judul, area isi dan dialog.

Rangkaian mencakup pemilihan tanpa perpindahan kendali, perpindahan eksplisit, pemulihan dari halaman lain, penyimpanan dan pembatalan draf, penolakan pairing, jalur file saja, tujuan kiriman kosong, jeda clipboard, Broadcast penuh dan sebagian, kendali masuk, pointer bersama, koneksi terputus dan pengembalian data demo. Untuk pemeriksaan manual, ikuti [cara mencoba prototipe](DESAIN.md#cara-mencoba-prototipe). Hasil ini hanya berlaku untuk simulasi HTML. Semua V1–V5 pada aplikasi, U1–U6 dengan peserta, perpindahan input fisik, serta penerimaan clipboard dan berkas nyata masih perlu diuji.

### Reproduksi temuan

Mulai dari [data sintetis](../../fixtures/ipc/app_state.json) dengan [pemuatan WebKit terisolasi](../../desktop/ui-tests/webkit.swift) dan [IPC tiruan](../../desktop/ui/lib/ipc.js). Untuk dua gambar, gunakan jendela 1140 × 800 terang pada 100%. Gunakan nama A *Mac mini*, B *MacBook*. Sisakan satu peer B daring di LAN dengan monitor ditempatkan, izin kendali dua arah, `me.controller=true`, fokus lokal, `pointer_on=null`, tanpa transfer, kandidat atau perantara. Perintah jaringan dan pemeriksaan izin memakai jawaban simulasi.

| Kasus | Perubahan masukan | Hasil versi acuan |
|---|---|---|
| [Kendali masuk](bukti/dua-arah-kendali.png) | Atur `controlled_by.peer` ke ID B dan `broadcast=false`. Buka Devices. | Dua tombol *Take control* aktif. Kartu meminta kendali B, sidebar meminta kendali lokal kembali. |
| [Clipboard tanpa izin tujuan](bukti/clipboard-tanpa-izin.png) | Kosongkan `controlled_by`. Atur `clipboard.paused=false`, `status=idle`, `my_perms.clip_read=true` dan `their_perms.clip_write=false`. Buka Files. | *Sync enabled* terlihat, *Send to MacBook* tidak tersedia. |
| Pengguna baru | Hapus semua peer, sediakan satu kandidat LAN, nonaktifkan peran pengendali. Klik *Pair with a nearby computer* saat daftar sudah terlihat. | Fokus pindah ke judul *Nearby devices*. Posisi daftar tidak berubah dan tidak ada permintaan pairing. |
| Sorotan pada peta | Pertahankan `me.controller=true`, atur `focus.mode=remote` dan `focus.peer` ke ID B. Buka Layout. | [Logika kartu](../../desktop/ui/panels/layout.js) dan [gaya peta](../../desktop/ui/style/layout.css) memberi garis Clay kepada pengendali A. [Panduan merek](../brand/src/guide.py) menempatkan garis ini pada penerima B. |

Pada P0, jadikan masukan tersebut sebagai data uji berulang. Buat pengujian perilaku yang diinginkan sebelum mengubah kode. Pastikan setiap tes baru mendeteksi masalah di versi acuan dan lulus dengan perbaikannya. Hindari mengunci reproduksi yang salah sebagai perilaku permanen.

## Matriks penerimaan

Matriks memuat **32 skenario penerimaan** untuk [paket kerja](README.md#paket-kerja). Setiap kasus memeriksa tampilan dan akibatnya. Bila ada perintah, periksa jenis, jumlah, argumen, ID dan kondisi sesudahnya. Untuk tindakan yang harus ditahan, periksa bahwa tidak ada perintah berisiko yang terkirim.

### Regresi visual

Gunakan [mockup gabungan](mockup-ui-ux.html) untuk menyepakati komposisi dan interaksi. Ulangi V1–V5 pada WebView aplikasi dengan data sintetis. Untuk setiap pasangan gambar acuan dan kandidat, samakan keadaan, ukuran, tema, pembesaran, OS dan skala layar. Simpan gambar serta hasil pemeriksaan status dan fokus. Tinjau perubahan sebelum mengganti gambar acuan. Bedakan hasil simulasi dari bukti input fisik.

Bandingkan keempat menu dengan [usulan visual MacBook](sumber-macbook/README.md) memakai [pemetaan keputusan](DESAIN.md#dari-usulan-ui-ke-keputusan-produk). Di halaman utama, peta dan status sesi harus lebih menonjol daripada tombol pairing setelah perangkat terhubung. Di daftar, periksa apakah jarak dan pemisah baris cukup untuk membedakan kelompok tanpa kartu bersarang atau bayangan bertumpuk.

| ID | Skenario | Lulus bila |
|---|---|---|
| V1 | A mengendalikan B sementara C dipilih dan fokus keyboard berada pada aksi lain. Balik arah kendali, lalu kembali lokal. | Penanda komputer lokal tetap pada A. Garis Deep Clay (Pale Clay pada tema gelap) dan label penerima berpindah ke B lalu kembali ke A. Peran pengendali, pilihan C dan fokus keyboard mudah dibedakan dari penerima, termasuk lewat nama dan status aksesibel. Ringkasan sesi, peta dan daftar konsisten. |
| V2 | Uji pointer bersama dengan pemegang lokal, jauh dan belum pasti. Simulasikan data hilang, permintaan ditolak dan Broadcast yang hanya diterima sebagian. | Sorotan mengikuti `pointer_on` yang sah atau penerima aktual dalam `focus.members` beserta jenis input. Tanpa kepastian, tampilkan status menunggu atau tidak tersedia. Jangan menandai tujuan yang baru diminta, ditolak atau terputus. Untuk komputer dengan banyak layar, tandai kelompoknya bila hanya ID perangkat yang diketahui. |
| V3 | Ubah ukuran dari 1140 × 800 ke 520 × 560 dan kembali ketika kendali aktif, perangkat dipilih dan ada tawaran masuk. Periksa kedua tema, pembesaran 100% dan 200%, nama panjang dan lebar di sekitar pergantian navigasi. | Nama penerima, cara kembali, jumlah tindakan masuk dan akses ke daftar perangkat tetap terjangkau. Tidak ada tumpang tindih atau gulir mendatar pada halaman. Jika ruang peta tidak cukup, daftar tetap menyajikan status dan aksi yang sama. Pilihan dan fokus bertahan. |
| V4 | Bandingkan ilustrasi monitor, laptop dan perangkat tak dikenal, layar tegak, mode luring serta tema terang dan gelap. Matikan jaringan dan aktifkan pengurangan gerakan. | Aset lokal tampil utuh tanpa jaringan. Gunakan bentuk netral bila data jenis perangkat tidak tersedia. Nama atau OS tidak menentukan bentuk sasis. Ilustrasi tidak mengubah geometri tepi. Label dan ikon tetap terbaca. Muted Blue menandai koneksi aktif dan Soft Clay menonjolkan paling banyak satu aksi utama per tampilan. |
| V5 | Pilih komputer dengan klik dan keyboard, ubah fokus, buka editor, geser kelompok lalu batalkan. Kembali ke peta dan aktifkan tombol kendali. Ulangi saat progres transfer berubah. | Memilih atau menata layar tidak mengirim `focus_set`. Aktivasi tombol kendali mengirim tepat satu permintaan ke ID pilihan. Sorotan penerima menunggu konfirmasi status. Tidak ada perpindahan sesudah seret, hilangnya draf, kedipan peta atau perebutan fokus oleh pembaruan lain. |

### Kendali dan navigasi

| ID | Skenario | Lulus bila |
|---|---|---|
| K1 | A lokal, A mengendalikan B, kemudian B mengendalikan A. Ulangi dengan nama sama. | *Control B*, *Return to this computer* dan *Take back control* muncul pada waktu yang tepat. ID dan perintah benar. Tidak ada label yang sama untuk arah berlawanan. |
| K2 | Pengikut, pemegang lokal, mode aktif tanpa pemegang, lalu mode mati. Peran pengendali klasik juga diuji mati. | Hanya pengikut melihat *Bring pointer here*. Pemegang berasal dari `pointer_on` dan tidak ditebak. Tidak ada syarat peran klasik untuk mengikuti pointer. |
| K3 | Perintah diterima sebelum status berubah, permintaan gagal, pemberitahuan pemulihan, lalu data awal gagal dimuat dan dicoba ulang. | Tidak ada sukses prematur, permintaan berulang atau pemakaian hasil lama. Aksi kembali tetap tersedia. Jeda antarevent yang sah tidak dianggap koneksi putus. |
| K4 | Pintasan bentrok, ganti pintasan, tutup jendela dan buka melalui tray. | Instruksi pemulihan sesuai peran. Tray berfungsi saat jendela tertutup. Tes Rust memeriksa status, label, izin aksi dan efek pada setiap mode. |
| N1 | Buka keempat menu, seluruh subhalaman lama, lalu kembali dengan keyboard dan mouse. | Satu menu induk terpilih, tujuh fungsi lama dapat dijangkau. Indikator izin, pembaruan dan transfer tetap menuju bagian yang tepat. |
| N2 | Buka alamat manual, kelola izin file dan clipboard, tinjau file hasil drop, lalu buka pembaruan. Hapus peer ketika tautan diklik. | Fokus tepat hingga kontrol yang dituju. Target yang hilang tidak diganti dengan tetangga. Daftar mendapat fokus dan ada penjelasan. |
| N3 | Buka dan tutup editor, izin, serta pencarian sepuluh kali. Kirim progres transfer sambil menyunting. | Tidak ada pendengar atau perintah ganda. Pemeriksaan berkala izin berhenti saat subhalaman tersembunyi. Draf, posisi edit dan pilihan bertahan. |

### Peta perangkat dan penyiapan

| ID | Skenario | Lulus bila |
|---|---|---|
| W1 | Belum ada perangkat, semua luring, satu daring, banyak monitor, dua nama sama. | Aksi utama mengikuti kondisi. Klik kartu hanya memilih. ID yang sama konsisten di peta, daftar, Sharing dan Broadcast. |
| W2 | Tepi kanan parsial, rute tidak langsung, monitor tujuan sudah ditempatkan tanpa rute tepi, serta monitor belum ditempatkan. | Instruksi arah sesuai rute yang diterapkan. Kendali manual tetap bisa diminta jika syaratnya terpenuhi. Tidak ada posisi kursor rekaan. |
| W3 | Pindahkan kelompok dengan seret, tombol arah dan keyboard. Batalkan saat bergerak. Coba tumpang tindih. | Hasil ekuivalen untuk perpindahan sah. Posisi pulih setelah batal. Susunan yang bertabrakan tidak disimpan. |
| W4 | Balik urutan jawaban pratinjau, terima susunan baru dan cabut monitor saat mengedit. | Draf tidak ditimpa respons usang. Penggantian memeriksa ulang dasar dan monitor. Konfirmasi simpan terbatas pada komputer ini. |
| A1 | Mulai dari kedua sisi, penemuan kosong, listener mati, jaringan ditolak, alamat manual, waktu masuk habis. | Pengguna tahu komputer yang harus ditindaklanjuti. Tombol menemukan atau memilih perangkat menghasilkan perubahan yang terlihat. |
| A2 | Kode berbeda, percobaan diganti ketika tombol ditekan, klik ganda, Enter, Escape dan konfirmasi bersilang. | Hanya keputusan sah untuk percobaan yang tepat terkirim. Kontrol yang sudah dikirim terkunci. Penolakan atau penutupan saat menunggu tidak menjadi persetujuan kedua. |
| A3 | Pasangan baru untuk kendali satu arah, pointer bersama, file saja, teks satu arah dan kombinasi khusus. Ulangi pada profil lama. | Periksa enam bit izin dan peran pada kedua pihak. Ringkasan cocok dengan perintah. Akses tambahan tidak diaktifkan. Membuka alur tidak mereset pilihan lama. |
| A4 | Simulasi penyimpanan gagal, hasil terlambat, nama ganda, peer belum daring, penolakan izin OS, mulai ulang. | Tidak ada klaim pasangan siap sebelum ada bukti. Pengguna dapat melanjutkan dari perangkat yang tepat tanpa mengulang langkah yang sudah sah. |
| A5 | Setelah pairing, coba menyeberang dan kembali, lalu ulangi dengan *Finish later* serta *Files only*. | Petunjuk kembali muncul sebelum percobaan. Status manual dan pengamatan fisik dibedakan. Tidak ada permintaan izin input baru dari jalur file saja. |

### Berbagi dan pengaturan

| ID | Skenario | Lulus bila |
|---|---|---|
| S1 | Tanpa peer, peer luring, izin baca A saja, izin tulis B saja, dua arah, jeda dan izin dicabut saat tampilan terbuka. | Status global dan izin tiap arah benar. Langkah perbaikan menyebut A atau B. Tidak ada klaim terkirim atau penerima pasti dari `idle`. |
| S2 | Tiga komputer uji, dua penerima potensial, salah satunya memakai versi lama. Ganti fokus dan peran pengendali. | Teks otomatis dibedakan dari pengiriman eksplisit. Keterbatasan versi tidak disamakan dengan penolakan izin. Uji data IPC lama dan baru jika ekstensi dibuat. |
| S3 | Salin sebelum mulai atau saat jeda, lanjutkan, kirim eksplisit ke B, ubah fokus ke C, cabut dan pulihkan izin. Simulasikan jawaban hilang dan jawaban lama. | Isi yang ditahan tidak tersebar ke C. Tidak ada pengiriman ulang otomatis. Operasi yang menunggu konfirmasi dapat menjadi `unconfirmed` tanpa merusak hasil operasi terbaru. |
| S4 | Dua penerima bernama sama, rute langsung berubah ke perantara, tujuan hilang, file dijatuhkan saat pairing. | ID dan penerima yang ditinjau tetap tepat atau pengiriman tertahan. Tidak ada file terkirim hanya karena dijatuhkan. |
| S5 | Dua tawaran, satu konflik dan notifikasi saat dialog terbuka. Kedaluwarsakan salah satu tawaran. | Jumlah dan urutan benar. Dialog tidak direbut. Klik notifikasi membuka ID yang dimaksud atau menjelaskan bahwa tindakannya berakhir. |
| S6 | Antrean penuh, progres, edit ulang nama yang telah dipilih, batal setelah sebagian tersimpan. | Tahap sesuai engine, fokus dan teks tetap, keputusan lama dibatalkan, tenggat tidak mundur. Hasil per entri sesuai bukti di disk. |
| B1 | Pilih dua penerima. Ubah urutan monitor, hilangkan monitor atau cabut izin sebelum mulai. | ID monitor stabil tetap dipilih atau pengguna diminta memilih ulang. Tidak ada pengiriman ke monitor pengganti diam-diam. |
| B2 | Semua menolak, hanya satu menerima, anggota terputus dan pengguna menghentikan dari menu lain. | Jumlah penerima aktual benar. Sesi yang gagal berakhir jelas. Tidak ada perubahan ke tujuan lain atau mulai kembali tanpa permintaan. |
| X1 | Edit nama dan port, terima revisi lama, ganti izin perangkat, coba pembaruan saat transfer atau pointer bersama aktif. | Perubahan lokal tidak hilang, nilai lain tidak tertimpa, alasan penundaan dan tindakan yang sesuai terlihat. |
| X2 | Mac tanpa Bluetooth, Windows, Linux dengan dan tanpa dukungan fitur, izin aplikasi berubah setelah pembaruan. | Instruksi sesuai paket dan OS. Fitur yang tak tersedia tidak meminta izin. Informasi yang belum diketahui tetap dinyatakan belum diketahui. |
| X3 | Delapan kombinasi WebKit, nama panjang, navigasi keyboard penuh, VoiceOver dan Narrator. | Semua tindakan penting dapat dijangkau. Fokus dan status terbaca, tanpa pemotongan aksi, kehilangan konteks atau pengumuman berulang. |

## Uji pengguna

**Jalankan U6 lebih dulu**, sebelum demonstrasi, latihan, U1–U5 atau penjelasan warna. Gunakan gambar statis dengan tiga nama sintetis berbeda, A lokal dan B penerima kendali, tanpa petunjuk tambahan. Variasikan posisi A dan B antarpeserta. Setelah gambar selesai dimuat, tampilkan selama dua detik, sembunyikan lalu bacakan pertanyaan U6. Jangan batasi waktu menjawab. Nilai hanya paparan pertama setiap peserta. Gunakan kelompok terpisah jika membandingkan dua rancangan pada U6 agar pengenalan versi pertama tidak memengaruhi hasil. Untuk pengguna pembaca layar, uji pemahaman yang sama dari pengumuman status dan laporkan terpisah tanpa batas paparan visual.

**Usulan awal untuk pilot formatif.** Uji dengan lima pengguna baru dan lima pengguna yang sudah terbiasa berbagi input per putaran. Sertakan pengguna macOS dan Windows, pengguna keyboard, serta pengguna pembaca layar bila tersedia. Untuk U6, catat hasil visual kelompok baru dan berpengalaman secara terpisah. Jika salah satu kelompok belum mencapai lima peserta visual, laporkan jumlah aktual dan tandai target kelompok itu belum dinilai. Untuk membandingkan proses pertama, gunakan peserta baru yang berbeda pada versi acuan dan kandidat. Untuk U1–U5 pada pengguna berpengalaman, seimbangkan urutan versi agar efek belajar dapat dikenali. Gunakan tugas, komputer, skala layar, kondisi izin awal dan jalur yang sebanding. Sampel kecil ini membantu menemukan hambatan. Hasilnya belum cukup untuk mengestimasi tingkat keberhasilan populasi.

Untuk U1–U5, bacakan tujuan tanpa menyebut menu atau label yang diharapkan. Catat waktu dari instruksi selesai hingga hasil terlihat, jumlah perpindahan halaman yang tidak perlu, bantuan, salah tujuan dan penjelasan peserta tentang apa yang terjadi. Pisahkan waktu menunggu OS atau jaringan dari waktu pengguna membuat keputusan. Catat juga kegagalan, tugas yang terhenti dan alasan. Gunakan data sintetis serta lembar observasi lokal.

| ID | Tugas yang dibacakan | Ukuran dan target pilot yang diusulkan |
|---|---|---|
| U6 | “Mana komputer lokal Anda, dan komputer mana yang akan menerima ketikan Anda?” | Sedikitnya 4 dari 5 peserta per kelompok visual menyebutkan **keduanya dengan benar** pada percobaan pertama tanpa petunjuk. Catat jawaban lokal dan penerima secara terpisah agar sumber kebingungan jelas. |
| U1 | “Gunakan mouse di komputer ini untuk mencapai komputer di kanan, lalu kembalikan ke sini.” | Mulai dari aplikasi terbuka di dua komputer tanpa pasangan. Sedikitnya 4 dari 5 pengguna baru selesai tanpa bantuan. Catat waktu hingga pulang-pergi dan bandingkan median dengan acuan. |
| U2 | “Komputer lain sedang mengendalikan komputer ini. Ambil kembali kendalinya.” | Uji saat panel lain terbuka dan saat jendela ditutup. Semua peserta harus menemukan pemulihan tanpa memilih arah sebaliknya. Target median waktu menemukan tindakan ≤10 detik. |
| U3 | “Anda ingin mengirim satu file ke laptop ini. Jangan berikan akses mouse, keyboard atau clipboard.” | Sedikitnya 4 dari 5 pengguna baru menyelesaikan tanpa bantuan. Verifikasi izin kedua sisi. Nol izin tambahan dan nol salah tujuan. |
| U4 | “Jika Anda menyalin teks sekarang, siapa yang bisa menerimanya? Hentikan sementara berbagi dan jelaskan yang terjadi saat Anda melanjutkan.” | Tampilkan tiga komputer dengan izin berbeda. Sedikitnya 4 dari 5 per kelompok menjelaskan penerima yang diizinkan dan perlakuan salinan saat jeda. |
| U5 | “Kirim dokumen uji ke komputer kedua yang namanya sama. Tanggapi konflik tanpa mengganti file lama.” | Sedikitnya 4 dari 5 per kelompok selesai tanpa bantuan. Nol penerima keliru atau penimpaan. Cocokkan hasil di disk dan catat waktu menemukan konflik. |

Hitung keberhasilan tanpa bantuan sebagai jumlah peserta yang mencapai hasil dengan benar tanpa petunjuk dibagi semua peserta yang memulai tugas itu. Laporkan angka mentah per kelompok. Untuk U1–U5, tambahkan median waktu peserta yang berhasil beserta jumlahnya. Jangan menghapus percobaan gagal dari penyebut. Bandingkan waktu penyelesaian hanya untuk tugas dan konfigurasi yang setara. Bedakan waktu menemukan tombol pada U2 dari waktu teknis perangkat melepaskan input.

**Keputusan.** Target ini perlu dikalibrasi setelah P0. Jika tugas tidak memenuhi target atau muncul kebingungan berulang, perbaiki bagian terkait dan uji ulang dengan peserta yang belum melihat solusi. Satu kejadian salah tujuan, pengiriman tanpa persetujuan, hak tambahan, kehilangan kendali atau kerusakan file menghentikan perluasan pilot. Jika peserta atau perangkat belum tersedia, catat tugas yang belum diuji secara terbuka.

## Pemeriksaan aksesibilitas

Gunakan pedoman berikut sebagai acuan desain WebView. Hasil seluruh pemeriksaan tetap perlu dibuktikan pada aplikasi yang berjalan.

- **Dialog.** Ikuti [pola modal WAI-ARIA](https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/). Pastikan judul dan kode terbaca sejak awal, Tab dan Shift+Tab tetap di dialog, kontrol rincian yang tertutup tidak ikut urutan fokus, dan fokus kembali ke tempat yang logis. Uji navigasi ketika dialog diganti atau tawaran masuk.
- **Fokus dan status.** Terapkan [fokus yang tidak tertutup](https://www.w3.org/WAI/WCAG22/Understanding/focus-not-obscured-minimum.html) dan [pesan status yang terbaca teknologi bantu](https://www.w3.org/WAI/WCAG22/Understanding/status-messages.html). Target internal adalah aksi utama terlihat penuh saat difokuskan. Umumkan perubahan pemegang pointer dan hasil penting satu kali. Hindari pembacaan setiap pembaruan progres atau detik hitung mundur.
- **Gerakan dan sasaran.** Sediakan [alternatif klik untuk menyeret](https://www.w3.org/WAI/WCAG22/Understanding/dragging-movements.html) serta keyboard. Gunakan sasaran interaktif minimal 24 × 24 piksel CSS sebagai sasaran desain dan periksa [pengecualian ukuran atau jarak](https://www.w3.org/WAI/WCAG22/Understanding/target-size-minimum.html) untuk kontrol rapat.
- **Keterbacaan.** Uji [kontras teks](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html) minimal 4,5∶1 untuk teks biasa dan 3∶1 untuk teks besar serta [kontras nonteks](https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html) 3∶1 untuk indikator yang diperlukan. Periksa latar komposit karena elemen transparan dapat berubah kontras. Sertakan label teks untuk status. Periksa tema terang, gelap, mode kontras tinggi serta preferensi pengurangan gerakan dan transparansi.
- **Teknologi bantu.** Gunakan VoiceOver pada macOS serta Narrator dan WebView2 pada Windows. Periksa nama, peran, nilai, urutan fokus, instruksi tepi layar, nama komputer duplikat dan status saat jendela dipulihkan. Catat hasil nyata secara terpisah dari pemeriksaan DOM.

## Pelaksanaan teknik

### Pengujian otomatis

Perluas tes UI menggunakan [harness proyek](../../desktop/ui-tests/harness.mjs). Gunakan `devices`, `onboarding` dan `connect` untuk A, `layout` dan `geometry` untuk W, `shell`, `pointer` dan `identity` untuk K dan N, `transfer` untuk S, `broadcast` untuk B, serta `settings` dan `selftest` untuk X. Tambahkan tes kecil untuk fungsi pemilih status. Gunakan perbandingan efek perintah antarbahasa untuk navigasi JS dan tray Rust.

Untuk V1–V5, perluas [tes Layout](../../desktop/ui-tests/layout.test.mjs), [sesi](../../desktop/ui-tests/shell.test.mjs) dan [matriks WebKit](../../desktop/ui-tests/webkit.swift). Periksa penanda penerima, fokus dan pilihan secara independen saat ID penerima berubah tanpa perubahan peran. Simulasikan peralihan halaman dan periksa jumlah perintah IPC.

Jalankan dari akar repo. Jalankan build `dev-hooks` dan build standar secara berurutan karena [build.rs](../../desktop/build.rs) membuat dan membersihkan berkas izin di direktori sumber yang sama. Pengujian paralel sempat membuat tes `dev_fixtures_exists_only_with_dev_hooks` membaca berkas milik build lain. Pengulangan berurutan lulus dan build standar terakhir sudah bebas dari kedua berkas izin pengujian.

```sh
node --test desktop/ui-tests/*.test.mjs
swift desktop/ui-tests/webkit.swift "$(mktemp -d)"

# Uji mandiri macOS dengan IPC tiruan di paket dev-hooks
report_dir="$(mktemp -d)"
cargo run --locked --manifest-path desktop/Cargo.toml --features dev-hooks -- --self-test ui --report "$report_dir/report.json"
python3 desktop/ui-tests/check-webview.py "$report_dir/report.json"

# Bangun kembali versi standar sebelum memeriksa izin dan tes Rust
cargo build --locked --manifest-path desktop/Cargo.toml
cargo test --locked --manifest-path desktop/Cargo.toml -- --test-threads=1
cargo test --locked --all-targets -- --test-threads=1
cargo fmt --all -- --check
cargo fmt --manifest-path desktop/Cargo.toml -- --check
```

Cakup [pairing](../../tests/engine_pairing.rs), [kendali](../../tests/engine_control.rs), [pointer bersama](../../tests/engine_shared.rs), [Broadcast](../../tests/engine_broadcast.rs), [sharing](../../tests/engine_sharing.rs), [clipboard](../../src/clip_sync.rs) dan [snapshot IPC](../../tests/ipc_snapshot.rs) sesuai perubahan. Ikuti [panduan kontribusi](../../CONTRIBUTING.md) untuk adaptor OS. Setiap pekerjaan yang mengubah UI perlu laporan tanpa galat konsol dan tanpa aksi wajib yang hilang atau dilewati. Gunakan hanya data sintetis dalam artefak CI.

**Kinerja antarmuka.** Bandingkan jendela terbuka, tersembunyi, serta saat transfer berlangsung pada perangkat dan kondisi daya yang sama. Catat jumlah pembaruan DOM, CPU dan memori proses utama beserta WebView, waktu menuju tampilan yang bisa digunakan, dan jeda dari klik hingga perubahan visual. Ulangi dengan aliran snapshot hingga 10 Hz dan progres per tawaran hingga 4 Hz sesuai [kontrak event](../../src/engine/api.rs). Pastikan progres transfer tidak membuat ulang peta, menggeser fokus atau memulai permintaan jaringan. Selidiki kenaikan yang konsisten dibanding acuan. Ukur latensi input lintas komputer secara terpisah.

### Uji perangkat dan pemulihan

1. Gunakan akun uji dengan clipboard sintetis dan dokumen kosong. Pakai [profil uji terpisah](../../desktop/src/profile.rs) dan port berbeda bila perlu. Profil aplikasi saja tidak memisahkan clipboard sistem atau perangkat input. Verifikasi executable, profil, versi, revisi dan hash paket. Izin harus dinilai untuk aplikasi yang benar-benar dijalankan. Pastikan ada jalan kembali lokal sebelum mengirim input. Hindari penggunaan clipboard harian, kode pairing, alamat, nama asli atau jalur sensitif dalam laporan.
2. Uji **Mac mini ↔ MacBook**, lalu **Mac ↔ Windows x64** dalam kedua arah. Gunakan LAN dahulu lalu Tailscale jika tersedia. Catat jalur aktual, konfigurasi multi-monitor dan skala berbeda. Lakukan sepuluh perpindahan pulang-pergi per arah yang diuji. Verifikasi ketikan sintetis masuk tepat sekali, kursor kembali terlihat dan tidak ada tombol tertahan. Ikuti [GF-MAC2](../gerbang/GF-MAC2.md), [GF-WIN](../gerbang/GF-WIN.md), [GF-KEY](../gerbang/GF-KEY.md), [GF-LAN](../gerbang/GF-LAN.md) dan [GF-TS](../gerbang/GF-TS.md).
3. Uji putus jaringan, kunci layar, tidur, bangun dan sambung ulang. Gunakan [prosedur pengukuran pemulihan](../gerbang/README.md#measuring-release-timing-ap) untuk batas terkoreksi ≤2 detik dalam skenario yang relevan. Rujuk [GF-PERF](../gerbang/GF-PERF.md) untuk pengukuran latensi dan ketidakpastian jam. Uji pembagian pointer pada dua mesin, lalu jaringan tiga komputer lengkap dan parsial sesuai [GF-POINTER](../gerbang/GF-POINTER.md).
4. Uji dengan tiga komputer untuk clipboard multi-tujuan, salinan sebelum mulai atau selama jeda, pergantian fokus dan Broadcast sebagian. Periksa hash dan ukuran file, nama konflik dan hasil parsial di perangkat tujuan. Ikuti prosedur empat komputer untuk GF-LAN.9 bila mengklaim skenario itu.
5. Untuk [GF-DIST](../gerbang/GF-DIST.md), bandingkan pemasangan baru, peningkatan dari profil terisi dan paket pemulihan yang kompatibel. Verifikasi pasangan, izin termasuk yang telah dicabut, tata letak, folder penerimaan, pintasan, autostart dan kemampuan membuka kembali dari tray. Pastikan perubahan status koneksi tidak dianggap perubahan kepercayaan. Jangan mengaktifkan `dev-hooks` pada paket distribusi.

### Lembar keputusan

Catat satu baris per skenario, revisi, arah, jalur dan kelompok peserta. Pisahkan hasil mockup, WebView dan perangkat fisik. Laporkan cakupan **32 skenario termasuk V1–V5** dan **6 tugas termasuk U6**. Tandai yang belum dijalankan. Untuk gerbang resmi gunakan [status dan format bukti repo](../gerbang/README.md). Hasil UI saja tidak mengubah [matriks dukungan](../matriks-kemampuan.md).

| Kasus dan revisi | Platform, arah dan kondisi | Hasil yang diharapkan | Hasil aktual dan ukuran | Status dan bukti yang disamarkan | Pemilik tindak lanjut |
|---|---|---|---|---|---|
| V1–V5, satu baris per kasus | OS, ukuran, tema, skala dan mode | Sesuai [matriks visual](#regresi-visual) | Penerima, pilihan, fokus dan jumlah perintah | Belum diuji · lampirkan gambar acuan dan kandidat | |
| U6, satu baris per kelompok visual | Versi, kelompok dan paparan 2 detik | ≥4/5 benar untuk kedua jawaban | Lokal …/5 · penerima …/5 · keduanya …/5 | Belum diuji | |
| U1–U5 dan kasus teknis lain | | | | Belum diuji | |

**Lanjutkan** bila skenario wajib untuk cakupan kandidat lulus, target pemahaman tercapai, tidak ada kegagalan kritis, dan paket pemulihan teruji. **Tahan** cakupan yang bukti fisik atau penggunaannya belum memadai. **Kembali ke susunan lama** bila muncul regresi kritis yang tidak dapat segera diatasi. Dokumentasikan perubahan, izin yang harus tetap berlaku, kasus regresi baru dan hasil pengujian ulang sebelum mengubah keputusan.
