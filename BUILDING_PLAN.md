# Rencana pembangunan Tetituts

Tetituts memungkinkan satu mouse dan keyboard fisik dipakai pada beberapa komputer Windows, Linux, dan macOS. Setiap komputer menjalankan Tetituts dan menampilkan aplikasinya di monitornya sendiri. Satu komputer bertindak sebagai **pengendali**. Komputer lain menjadi **tujuan** setelah penggunanya menyetujui pemasangan. Ketiga keluarga OS ditargetkan untuk kedua peran. Cakupan yang dapat dipakai pada tiap rilis mengikuti hasil uji per peran, fitur, dan jalur koneksi.

## 1. Pengalaman pengguna

1. **Pasang dan hubungkan.** Pengguna membuka Tetituts di kedua komputer. Pada pengendali, ia memilih nama perangkat yang ditemukan, memasukkan IP atau hostname, atau memilih Bluetooth. Pengguna memverifikasi identitas pasangan sesuai langkah di bagian 6 dan mengonfirmasi di kedua perangkat. Aplikasi menampilkan izin kendali, Broadcast, clipboard, dan file secara terpisah.
2. **Susun layar.** Buka **Tata letak layar**, klik **Identifikasi**, lalu seret monitor atau kelompok monitor PC ke posisi yang sesuai dengan meja. Editor menyorot bagian tepi yang dapat dilintasi kursor. Klik **Terapkan** untuk mengaktifkan susunan baru. Pemilih perangkat tetap tersedia untuk PC yang tidak ditempatkan pada peta, termasuk PC di lokasi lain.
3. **Kendalikan satu PC.** Saat kursor melewati tepi yang terhubung, mouse dan keyboard berpindah bersama. Indikator pada pengendali menunjukkan nama tujuan. Pindah fokus menunggu tombol mouse atau tombol keyboard yang sedang ditahan dilepas, dengan pengecualian untuk alur drag file yang dikenali.
4. **Kendalikan beberapa PC bersamaan.** Dalam mode *Broadcast*, pengguna memilih grup dan jenis input. Aplikasi menampilkan tujuan yang siap dan tujuan yang tidak tersedia. Setiap tujuan perlu mengizinkan mode ini. Koordinat klik dipetakan secara proporsional ke monitor yang dipilih pada tiap PC. Klik yang sama dapat mengenai elemen berbeda apabila tata letak jendela berbeda. Pada Wayland, pengiriman menunggu aktivasi capture. Penghentian berasal dari pengendali atau opsi **Ambil alih** di tujuan. Tujuan yang tersambung kembali harus dipilih ulang.
5. **Salin antar-PC.** Pengguna menyalin teks atau file di A, berpindah ke B, lalu menempel dengan pintasan yang berlaku di B. Untuk file, tunggu indikator **Siap ditempel**. Alur ini juga berlaku antara dua PC tujuan, dengan penerima ditampilkan sebelum transfer. Pengguna memilih tujuan clipboard atau file secara individual saat Broadcast aktif.
6. **Seret file.** Pada pasangan yang mendukung drag native, pengguna menyeret file dari pengelola file di A, melintasi batas layar, lalu melepasnya pada folder pilihan di B. Pada pasangan yang mendukung zona drop, pengguna menjatuhkan file ke panel Tetituts di A yang menampilkan nama PC dan folder penerimaan di B. Panel *Transfer* menampilkan progres, pembatalan, serta konflik nama. Kedua operasi menyalin file dan mempertahankan sumber.

### Editor tata letak layar

**Tampilan.** Editor tersedia setelah pairing dan dapat dibuka kembali dari pengaturan pengendali. Peta menampilkan satu kartu bernomor per monitor, dikelompokkan menurut nama PC. Kartu mengikuti proporsi resolusi logis dan orientasi monitor. Label menandai pengendali, perangkat offline, dan perangkat yang belum ditempatkan. Tombol **Identifikasi** menampilkan nomor yang sama pada monitor fisik yang dapat dijangkau.

**Susun dengan drag and drop.** Seret kartu monitor untuk memindahkan posisinya. Pada PC dengan beberapa monitor, menyeret kartu memindahkan kelompoknya dengan susunan internal yang mengikuti pengaturan OS. Saat kartu mendekati tepi yang cocok, posisinya menempel ke tepi dan segmen yang dapat dilalui kursor langsung disorot. Pengguna tetap bisa menggeser kartu sepanjang tepi untuk menyesuaikan tinggi layar. Untuk susunan bertingkat, tepi atas dan bawah bekerja dengan cara yang sama. Sebagai alternatif drag, pilih kartu dengan Tab dan geser dengan tombol panah. Escape membatalkan pemindahan yang sedang berlangsung.

**Tepi perpindahan.** Hanya segmen tepi luar dari dua PC berbeda yang bersinggungan sepanjang jarak positif yang menjadi jalur perpindahan. Sudut yang hanya bersentuhan di satu titik tidak membentuk jalur. Misalnya, jika layar MacBook lebih rendah dari monitor Windows di sebelahnya, hanya bagian tepi yang sejajar yang disorot. Saat kursor melintasinya, titik masuk dihitung secara proporsional pada segmen pasangan dan dikonversi ke koordinat lokal tujuan. Jika susunan bertumpang tindih, editor menandai benturan dan mengembalikan kartu ke posisi draf terakhir yang valid saat dilepas.

**Terapkan dan pulihkan.** Drag hanya mengubah draf. **Terapkan** memvalidasi susunan terhadap monitor yang terdeteksi dan menyimpan tata letak aktif. Jika kendali sedang berjalan, akhiri sesi sesuai bagian 6 sebelum mengaktifkan jalur baru. **Batal** mengembalikan susunan aktif. Setelah diterapkan, pengguna dapat mencoba melintasi tepi yang disorot dan melihat perangkat yang menerima fokus. Saat monitor atau PC terputus, simpan posisi dan tandai sebagai offline. Nonaktifkan segmen menuju perangkat itu hingga tersedia kembali. Jika orientasi atau susunan internal berubah, hitung ulang segmen dan tandai konflik untuk diperiksa. Monitor baru atau yang identitasnya belum pasti masuk ke **Belum ditempatkan**.

## 2. Pilihan koneksi

| Kondisi | Perilaku Tetituts | Jika gagal |
|---|---|---|
| Ethernet/LAN atau Wi-Fi pada segmen lokal yang sama | Iklankan layanan `_tetituts._tcp.local.` melalui mDNS/DNS-SD. Tampilkan nama, lalu hubungi port dari record layanan ketika pengguna memilihnya. | Beri pilihan IP/hostname dan port. Bedakan perangkat yang ditemukan dari perangkat yang sudah dipercaya. |
| Tujuan dapat dijangkau tetapi tidak ditemukan | Hubungkan langsung lewat IPv4, IPv6, atau hostname. Ingat alamat terakhir milik perangkat yang sudah dipasangkan. | Bedakan nama gagal diurai, koneksi habis waktu, dan layanan tujuan belum aktif. IP manual tetap memerlukan rute dan izin firewall. |
| Berbeda jaringan atau jalur langsung terhalang | Gunakan klien Tailscale yang aktif di kedua PC dengan rute dan izin tailnet ke tujuan. Terima IP tailnet atau nama MagicDNS. Tailscale memilih jalur langsung atau relay. Pairing Tetituts tetap diperlukan. | Tampilkan hasil resolusi nama dan uji koneksi ke layanan. Jika gagal, minta pengguna memeriksa aktivitas Tailscale, firewall tujuan, dan izin tailnet ke port aplikasi. |
| Hanya Bluetooth tersedia | Gunakan BLE GATT antar-aplikasi. Deteksi kemampuan central/peripheral sebelum pairing dan tampilkan fitur yang tersedia untuk pasangan adaptor. Peran radio terpisah dari peran pengendali/tujuan. | Jika peran radio atau fitur tidak didukung, tampilkan keterbatasannya. Untuk file yang melebihi batas BLE, tawarkan jalur IP jika tersedia. |

Satu komputer bisa memiliki beberapa alamat. Setelah autentikasi, satukan entri berdasarkan kunci perangkat. Saat rute putus, aplikasi boleh menyambungkan kembali transport melalui jalur lain yang sudah diizinkan dan memeriksa ulang identitas. Pengguna harus memilih ulang tujuan untuk memulai kendali. Resume file hanya berlaku untuk transfer yang masih diizinkan dan memiliki bagian terverifikasi.

Dasar penemuan lokal dan koneksi antarlokasi mengikuti spesifikasi serta perilaku jaringan yang didokumentasikan. [RFC 6762](https://www.rfc-editor.org/rfc/rfc6762) · [RFC 6763](https://www.rfc-editor.org/rfc/rfc6763) · [Tailscale MagicDNS](https://tailscale.com/docs/features/magicdns) · [Jenis koneksi Tailscale](https://tailscale.com/docs/reference/connection-types) · [Kebijakan akses Tailscale](https://tailscale.com/docs/features/access-control/grants/grants-explained)

## 3. Arsitektur dan keputusan teknis

**Usulan awal:** satu aplikasi desktop dengan inti Rust dan UI pengaturan menggunakan Tauri. Inti berjalan dalam sesi pengguna, tetap aktif ketika jendela pengaturan ditutup, dan menyediakan menu tray atau menu bar. Peristiwa mouse dan keyboard diproses langsung oleh inti dan adaptor native. UI hanya mengubah pengaturan atau menampilkan status. Penggunaan lokal cukup dengan pemasangan antarperangkat, tanpa akun Tetituts atau server pusat.

| Komponen | Tanggung jawab |
|---|---|
| UI desktop | Penyiapan izin, daftar perangkat, permintaan pemasangan, editor tata letak monitor dengan draf drag and drop, pemilih grup, status fokus, dan panel transfer. |
| Pengelola sesi | Menyimpan identitas tepercaya dan izin, memilih rute, menegosiasikan versi protokol serta kemampuan, menjaga koneksi ke banyak PC, dan mendeteksi putus sambungan. |
| Router input | Menentukan penerima setiap event, menggunakan segmen tepi tata letak aktif, memetakan layout keyboard, menggabungkan gerak mouse ketika antrean penuh, serta menjaga urutan tekan/lepas. |
| Adaptor sistem operasi | Menangkap atau menerapkan input yang disetujui, membaca geometri monitor, menangani izin OS, clipboard, dan operasi drag/drop native. |
| Pengelola transfer | Menawarkan teks atau daftar file, menerima persetujuan, mengirim data bertahap, memeriksa integritas, menyelesaikan konflik, serta membersihkan transfer sementara. |

**Model tata letak.** Simpan posisi tiap kelompok PC dan kaitkan monitor dengan identitas perangkat serta ID monitor dari adaptor jika stabil. Gunakan satu fungsi geometri di inti Rust untuk menghitung segmen, baik saat editor meminta pratinjau maupun saat router menerapkan tata letak. Editor Tauri menampilkan kartu dan menangani drag. Ketika pengguna menerapkan perubahan, inti memeriksa ulang geometri, kemampuan adaptor, dan ketersediaan tujuan sebelum mengganti susunan aktif. Pada Wayland, segmen memicu capture hanya jika compositor menerima penghalang yang sesuai.

**Topologi awal berbentuk bintang.** Pengendali terhubung ke setiap tujuan. Untuk salin dari tujuan B ke tujuan C, pengendali memeriksa izin berbagi keluar milik B dan izin menerima milik C. Tawaran dan status transfer menyebut kedua perangkat. Data dialirkan setelah pengguna memilih C dan C mengizinkan tawaran sesuai pengaturannya. UI menjelaskan bahwa pengendali merupakan perangkat tepercaya yang dapat membaca data yang diteruskan.

**Protokol IP awal memakai TCP dengan TLS 1.3.** Satu port TCP mendengarkan koneksi kendali dan koneksi data yang terpisah. Tentukan port bawaan dan opsi penggantinya pada fase 0, lalu gunakan nilai yang sama pada konfigurasi listener, iklan mDNS, installer, dan panduan firewall/Tailscale. Koneksi data mengautentikasi kunci perangkat yang sama dan harus merujuk ke sesi kendali terautentikasi serta tawaran transfer yang masih sah. Identitas sesi dan transfer diperiksa sebelum menerima data. Negosiasikan versi dan kemampuan per arah, serta batasi ukuran pesan dan antrean. Gunakan antrean per tujuan dan batasi laju transfer ketika latensi input memburuk. [TLS 1.3](https://www.rfc-editor.org/rfc/rfc8446)

**Bluetooth memiliki karakteristik berbeda.** Prototipe membuktikan kanal aplikasi dua arah yang terautentikasi dengan identitas yang sama seperti jalur IP, fragmentasi sesuai ukuran paket hasil negosiasi, antrean dengan prioritas input, dan pelepasan kendali saat radio putus. Uji dengan adaptor fisik dan mouse Bluetooth aktif. Mulai dari satu tujuan BLE, lalu ukur jumlah tujuan yang stabil dan kombinasi BLE + IP. Catat latensi input, laju file, ukuran transfer yang layak, dan perilaku reconnect per pasangan adaptor. Tetapkan ambang latensi dan laju sebelum uji penerimaan fase 4 berdasarkan pengukuran fase 0. Dukungan input, teks, dan file masing-masing memerlukan hasil lulus. [Windows Bluetooth GATT](https://learn.microsoft.com/en-us/windows/uwp/devices-sensors/gatt-server) · [Kemampuan peripheral Windows](https://learn.microsoft.com/en-us/uwp/api/windows.devices.bluetooth.bluetoothadapter.isperipheralrolesupported?view=winrt-28000) · [Apple Core Bluetooth](https://developer.apple.com/documentation/corebluetooth/cbperipheralmanager)

## 4. Implementasi per sistem operasi

| Platform | Kendali input | Clipboard dan file | Pembuktian pertama |
|---|---|---|---|
| Windows | Adaptor Win32 menangani pengambilan dan penahanan input lokal saat fokus berada di PC lain. Tujuan menerapkan input dengan SendInput. | Clipboard Win32 dan OLE untuk data file serta drag/drop Explorer. | Pastikan satu ketikan hanya masuk ke tujuan. Uji monitor dengan DPI berbeda dan batas hak akses UIPI saat aplikasi tujuan berjalan dengan hak lebih tinggi. |
| macOS | Quartz event tap menangani input sumber dan Quartz event posting menerapkan input di tujuan. Tuntun pengguna memberi izin sesuai peran dan periksa hasilnya. | NSPasteboard untuk teks dan URL file, AppKit file promises untuk alur drag yang kompatibel. | Uji Finder, Retina, penolakan atau pencabutan izin, serta pemulihan setelah sleep. |
| Linux X11 | Uji pengambilan kendali pointer/keyboard X11 dan penerapan input dengan XTest. | Selection CLIPBOARD dan target MIME pengelola file, termasuk daftar URI lokal. | Uji tombol modifier, kepemilikan clipboard setelah aplikasi sumber ditutup, dan drop pada pengelola file terpilih. |
| Linux Wayland | Gunakan portal InputCapture di sumber dan RemoteDesktop di tujuan dengan libei/EIS jika tersedia. Pilihan tujuan atau grup menyiapkan capture. Pengiriman mulai setelah compositor mengaktifkan capture pada penghalang tepi. | Gunakan portal clipboard jika diberikan dan integrasi drag/drop yang didukung desktop. | Uji GNOME dan KDE Plasma secara terpisah. Uji aktivasi tepi, penolakan izin, pelepasan capture, perubahan monitor, dan tujuan yang hanya mendukung sebagian fitur. |

Windows membatasi tujuan yang dapat menerima SendInput. Pada Wayland, capture dan penerapan input berasal dari portal berbeda. Jika compositor menghentikan capture atau mengubah zona monitor, aplikasi menghentikan pengiriman, memperbarui penghalang, dan menunggu aktivasi baru. Verifikasi pintasan penghentian selama capture pada tiap backend. Jika pintasan aplikasi tidak tersedia, tunjukkan cara penghentian compositor yang telah diuji dan opsi **Ambil alih** di tujuan. Fitur kendali diuji dalam sesi desktop pengguna yang sudah masuk dan terbuka. [Microsoft SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput) · [Apple Quartz event taps](https://developer.apple.com/documentation/coregraphics/cgevent/tapcreate(tap:place:options:eventsofinterest:callback:userinfo:)) · [XDG InputCapture](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.InputCapture.html) · [XDG RemoteDesktop](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html)

## 5. Perilaku input, clipboard, dan file

**Input.** Kirim identitas tombol fisik beserta status tekan/lepas. Tetapkan layout keyboard tujuan dan sediakan opsi pemetaan Ctrl/Cmd untuk pintasan umum. Uji karakter beraksen, dead key, AltGr, IME, scroll halus, drag seleksi biasa, dan mouse dengan tombol tambahan. Hitung transisi kursor dengan koordinat logis dan posisi relatif pada tepi monitor agar perpindahan konsisten pada layar berotasi atau berskala berbeda. Tujuan melacak tombol yang sedang ditekan oleh sesi Tetituts dan melepasnya ketika fokus hilang, pengendali berhenti merespons, PC terkunci, atau izin dicabut.

**Clipboard teks.** Mulai dengan teks Unicode dua arah. Beri setiap salinan ID asal dan nomor perubahan untuk mencegah pantulan A → B → A. Kaitkan tawaran dengan tujuan yang dipilih dan perubahan clipboard lokal saat tawaran diterima. Sebelum menerbitkan isi, periksa kembali tujuan aktif, tawaran terbaru, perubahan clipboard lokal, serta izin kedua sisi. Batalkan penyiapan jika pengguna berpindah tujuan, membuat salinan baru, menjeda berbagi, atau mencabut izin. Sediakan opsi kirim eksplisit ketika akses clipboard otomatis tidak tersedia atau pengguna menghendakinya. [XDG Clipboard](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Clipboard.html)

**Copy/paste file.** Kirim tawaran berisi nama relatif, ukuran, dan ID transfer setelah tujuan dipilih dan izin berbagi diperiksa. Untuk rilis awal, siapkan salinan lokal yang terverifikasi di cache privat tujuan. Tampilkan **Menyiapkan file. Clipboard lokal masih aktif** selama penyiapan. Paste pada tahap ini tetap diproses oleh OS menggunakan isi clipboard lokal. Setelah pemeriksaan yang sama dengan clipboard teks berhasil dan adaptor menerbitkan referensi file lokal, tampilkan **Siap ditempel**. Pengguna kemudian menempel ke folder yang dipilih melalui pengelola file yang sudah diuji. Tetapkan kuota cache dan masa simpan yang cukup untuk paste ulang. Saat referensi kedaluwarsa atau izin dicabut, lepaskan clipboard hanya jika Tetituts masih memiliki entri itu. Bersihkan cache setelah referensi dilepas dan pembacaan aktif berakhir.

**Drag lintas layar.** Buktikan dua langkah secara terpisah. Pertama, Tetituts menerima payload drag dari pengelola file sumber. Kedua, Tetituts memulai drag native pada tujuan selama tombol fisik yang sama masih ditahan. Uji Explorer → Finder dan Finder → Explorer secara independen, lalu perluas ke pengelola file Linux yang ditargetkan. Uji drop pada subfolder pilihan, Escape selama perpindahan, serta putus koneksi sebelum drop. Gunakan zona drop Tetituts dengan folder penerimaan yang dipilih sebagai alur yang dapat dirilis tersendiri. Ikat transfer drag ke satu tujuan, satu gesture, dan persetujuan yang masih berlaku. [Microsoft Shell Clipboard Formats](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard) · [Microsoft RegisterDragDrop](https://learn.microsoft.com/en-us/windows/win32/api/ole2/nf-ole2-registerdragdrop) · [Apple AppKit file promises](https://developer.apple.com/documentation/appkit/supporting-drag-and-drop-through-file-promises)

**Integritas transfer.** Saat Tetituts menulis langsung ke folder penerima, buat file sementara pada volume tujuan, verifikasi ukuran dan hash, lalu terbitkan dengan operasi yang menjaga file yang sudah ada. Untuk paste atau drop yang dikerjakan pengelola file, Tetituts memverifikasi salinan yang disediakan dan menguji perilaku konflik dari pengelola file tersebut. Validasi nama relatif dan pastikan operasi tetap berada di folder tujuan, termasuk jika ada symlink atau junction di jalur. Abaikan tautan simbolis dari sumber dan beri pemberitahuan. Batasi kedalaman, jumlah entri, ruang disk, dan transfer bersamaan. Simpan progres hanya untuk putus jaringan yang dapat dipulihkan, lalu verifikasi identitas sumber, tujuan, tawaran, dan bagian data sebelum resume. Jika sumber berubah, tawarkan mulai kembali. Pembatalan atau pencabutan izin membersihkan data sementara milik transfer.

## 6. Persetujuan, privasi, dan pemulihan

- **Pairing sebelum kendali.** Untuk prototipe, bandingkan fingerprint SHA-256 penuh dari sertifikat perangkat lewat jalur yang sudah dipercaya, lalu verifikasi kepemilikan kunci pada kedua endpoint melalui TLS. Prototipe menyematkan sertifikat yang tepat. Sertifikat pengganti memerlukan pairing baru. Untuk alur pengguna dengan kode singkat, pilih mekanisme pembanding yang telah ditinjau dan mengikat kode ke pertukaran kunci. Luluskan mekanisme itu sebelum memasukkannya ke MVP. Tujuan membuka mode pemasangan secara lokal, percobaan dibatasi, permintaan kedaluwarsa, dan kedua perangkat harus menyetujui. Simpan kunci privat di penyimpanan kredensial OS.
- **Pairing PC jauh.** Pilihan awal adalah pairing saat kedua komputer dapat diakses, kemudian gunakan koneksi Tailscale dengan identitas yang sama. Jika komputer sudah berjauhan, seseorang di tujuan perlu membuka mode pemasangan, memverifikasi identitas lewat percakapan yang sudah dipercaya, dan menyetujui permintaan. PC baru tanpa akses ke layar tujuan perlu dipasangkan ketika akses tersedia.
- **Izin dan pengambilalihan.** Setiap endpoint mengatur izin per arah untuk kendali, Broadcast, clipboard, dan file. Tampilkan indikator kendali di kedua sisi. Pencabutan izin menghentikan operasi terkait, membatalkan tawaran, dan membersihkan transfer yang ditolak. Pencabutan kepercayaan menutup semua koneksi pasangan. Pengguna dapat memilih **Ambil alih** di tujuan dan **Kembali ke komputer ini** di pengendali, sesuai cara penghentian platform di bagian 4.
- Batasi informasi mDNS ke data yang diperlukan untuk menemukan layanan. Log diagnostik cukup memuat waktu, status koneksi, jenis rute, latensi, ukuran transfer, dan kode kesalahan. Jangan merekam ketikan, isi clipboard, nama file pribadi, atau kunci.

### Sesi kendali dan pemulihan input

1. **Mulai.** Setiap tujuan hanya memberi satu izin kendali aktif dengan ID baru dan tenggat lokal yang singkat. Pengendali mengirim input setelah tujuan mengonfirmasi izin. Tujuan hanya menerapkan event dari koneksi dan ID yang aktif, dengan urutan yang lebih baru dan izin yang masih berlaku. Penggabungan gerak dilakukan sebelum antrean kirim dengan tetap menjaga urutan klik, scroll, dan tombol.
2. **Pertahankan.** Perbarui tenggat dengan heartbeat yang menanggapi tantangan terbaru dari tujuan. Kaitkan batas perpanjangan pada waktu tantangan dibuat menurut jam monotonik tujuan. Balasan terlambat atau sesi yang sudah berakhir memerlukan izin kendali baru. Tetapkan masa berlaku dan interval heartbeat berdasarkan pengukuran, dengan target pelepasan pada bagian 8. Antrean penuh untuk event tekan/lepas membatalkan kendali dan memicu pelepasan.
3. **Hentikan.** Saat ada pengambilalihan, izin dicabut, capture dihentikan, lock, logout, atau masa berlaku habis, tujuan menonaktifkan ID sebelum memproses input berikutnya, membuang antrean lama, dan melepas tombol yang dicatat sebagai milik sesi. Pengendali segera berhenti mengirim dan mengembalikan input lokal. Jalur input dan pemantauan sesi harus tetap responsif selama transfer file berlangsung.
4. **Pindah atau pulih.** Dalam mode Fokus, pindah ke tujuan lain setelah tujuan lama mengonfirmasi pelepasan atau setelah sisa masa berlaku terburuk terlewati, dihitung dari perpanjangan terakhir yang mungkin diterima. Jika putus koneksi atau pengguna mengambil alih, tujuan harus dipilih ulang. Tombol yang masih ditahan saat sesi berakhir harus dilepas secara fisik sebelum dapat menghasilkan penekanan baru. Dalam Broadcast, satu tujuan yang gagal dikeluarkan dari sesi grup dan tujuan lainnya tetap menerima input.

## 7. Roadmap dan kriteria keluar

Rencana kapasitas memakai asumsi dua engineer desktop/sistem penuh waktu dan QA paruh waktu. Anggaran awal sampai MVP internal adalah **7–10 minggu** jika pasangan prioritas lulus fase 0. Hitung ulang setelah hasil fase 0. Tetapkan jadwal beta setelah OS, pengelola file, adaptor, dan fitur yang wajib lulus dipilih berdasarkan matriks pengujian.

| Fase | Estimasi | Hasil yang harus didemonstrasikan |
|---|---|---|
| 0 — Pembuktian teknis | 2–3 minggu sebagai anggaran awal | Demo dua PC beda OS lewat IP manual dengan pairing, input, pengambilalihan, dan pemulihan saat paket berhenti. Pilih port, versi platform, dan hardware uji. Rekam hasil drag dua arah, capture GNOME/KDE, dan BLE tanpa IP secara terpisah. Buat build awal dengan identitas aplikasi yang stabil dan uji alur izin pada mesin bersih. |
| 1 — Koneksi dan kepercayaan | 2–3 minggu setelah fase 0 lulus untuk pasangan prioritas | Pair, tolak, sambung kembali, dan cabut perangkat. Demo Ethernet/Wi-Fi, IP manual saat multicast diblokir, serta dua jaringan terpisah via Tailscale dengan pairing awal dan layanan di satu port. |
| 2 — MVP kendali dan teks | 3–4 minggu | Satu pengendali berpindah di antara setidaknya dua tujuan berbeda OS. Editor menampilkan monitor yang terdeteksi, mendukung drag dan snap, menunjukkan segmen aktif, serta menyimpan posisi. Uji perpindahan sesuai peta, pelepasan input, dan clipboard teks dua arah. Rilis internal dibatasi pada pasangan yang telah lulus. |
| 3 — Broadcast dan file | Estimasi ulang setelah fase 0 | Dua tujuan menerima jenis input yang dipilih secara bersamaan. File dan folder dapat disalin, termasuk B → C. Uji clipboard lama saat transfer belum siap dan uji penghentian kendali selama transfer besar. |
| 4 — Drag native, zona drop, dan Bluetooth | Estimasi per fitur setelah fase 0 | Setiap arah drag native melewati uji gesture penuh. Zona drop lulus uji folder penerimaan. BLE lulus uji untuk setiap fitur yang akan ditawarkan pada pasangan adaptor, termasuk variasi BLE saja dan BLE + IP. |
| 5 — Beta dan distribusi | Setelah cakupan beta dan matriks lulus disepakati | Installer Windows bertanda tangan, aplikasi macOS bertanda tangan dan dinotarisasi, serta paket Linux teruji. Uji pemasangan bersih, upgrade yang mempertahankan pairing, dan pemulihan versi pada konfigurasi yang didukung. |

**Keputusan akhir fase 0.** Untuk tiap fitur dan arah, catat konfigurasi, hasil yang dapat diulang, batasan, dan pekerjaan tersisa. Jika pembuktian drag native gagal, beta dapat menawarkan zona drop dengan label dan kriteria tersendiri. Jika Bluetooth lulus untuk input dan teks saja, UI menampilkan cakupan tersebut dan transfer file BLE tetap menjadi target pengembangan. Jika capture Wayland gagal pada suatu backend, rilis dapat mengaktifkan peran tujuan yang telah lulus pada backend itu. Beta yang dipromosikan untuk ketiga OS perlu membuktikan masing-masing keluarga OS sebagai pengendali dan tujuan pada setidaknya satu konfigurasi yang dipublikasikan. Dukungan setiap pasangan ditetapkan oleh hasil ujinya sendiri.

## 8. Pengujian dan keputusan rilis

| Area | Kriteria penerimaan yang diusulkan |
|---|---|
| Kompatibilitas | Untuk cakupan penuh, uji sembilan pasangan berarah pengendali → tujuan, termasuk OS sejenis. Pecah Linux menjadi X11, GNOME Wayland, dan KDE Wayland di kedua peran. Catat versi OS, backend portal, pengelola file, adaptor, koneksi, dan hasil tiap fitur. Lakukan uji cepat di VM jika sesuai. Gunakan dua endpoint independen untuk pasangan sesama OS dan hardware fisik untuk memvalidasi capture, drag, Bluetooth, dan konfigurasi monitor yang diklaim. |
| Banyak perangkat | Uji satu pengendali dan tiga tujuan, perpindahan A → B → C, Broadcast ke subset, dan satu tujuan lambat atau putus. Hanya anggota pilihan menerima input. Dalam mode Fokus, buktikan tujuan baru menerima input setelah pelepasan tujuan lama atau habisnya batas masa kendali. |
| Editor dan tepi layar | Uji identifikasi monitor, drag dan snap, perpindahan dengan keyboard, benturan, **Batal**, dan pemulihan layout setelah aplikasi dibuka ulang. Uji tepi yang hanya sejajar sebagian, sudut yang bersentuhan, susunan vertikal, layar potret, skala DPI berbeda, dan PC dengan dua monitor. Verifikasi kursor melintas hanya pada segmen yang ditampilkan aktif. Putuskan dan sambungkan kembali satu monitor untuk memastikan posisi tersimpan dan jalur hanya aktif saat tersedia. |
| Respons input | Pada LAN kabel tanpa beban, target awal p95 ≤ 20 ms dari event diterima inti pengendali sampai adaptor tujuan menyerahkannya ke OS. Ukur dengan jam tersinkronisasi dan catat galat sinkronisasi. Ulangi saat transfer file 1 GiB, dengan target p95 ≤ 40 ms. Ukur Wi-Fi, Tailscale langsung, relay, dan BLE secara terpisah. |
| Putus sambungan | Cabut kabel dan simulasikan penghentian paket dua arah atau satu arah tanpa menutup TCP. Tahan Ctrl dan tombol mouse, lakukan pengambilalihan atau failover, lalu pulihkan jalur lama. Target awal semua tombol milik sesi dilepas dalam maksimal 2 detik sejak pertukaran terakhir yang dapat memperbarui masa kendali. Target nol klik atau ketikan lama setelah ID sesi dinonaktifkan. Ulangi saat pengendali crash, sleep, lock, dan saat transfer file memenuhi antrean. |
| Clipboard dan file | Uji paste sebelum dan sesudah **Siap ditempel**, salinan lokal baru di tengah transfer, perubahan tujuan, pencabutan izin, serta alur B → C. Uji Unicode, salin cepat, multi-file, file kosong, folder bertingkat, nama bentrok, disk penuh, batal, dan resume. Hash sumber dan tujuan harus sama. Uji file 1 GiB pada jalur IP. |
| Drag native | Untuk setiap arah yang diklaim, mulai di pengelola file sumber, lintasi tepi sambil menahan tombol yang sama, dan lepaskan di subfolder pilihan pada tujuan. Verifikasi file muncul di sana dan sumber tetap utuh. Uji batal dan jaringan putus sebelum drop. |
| Zona drop | Jatuhkan file di panel yang menyebut PC dan folder tujuan. Verifikasi hasil hanya muncul di folder itu, konflik nama ditangani, dan sumber tetap utuh. |
| Bluetooth | Matikan jalur IP di kedua sisi dan uji pairing, input, teks, serta file hingga batas ukuran yang ditetapkan. Ulangi dengan mouse fisik Bluetooth aktif, gangguan radio, dan tujuan BLE + IP sekaligus. Catat peran adaptor, latensi, laju transfer, dan jumlah koneksi yang lulus. Target input tetap memenuhi ambang yang ditetapkan saat ada transfer BLE. |
| Persetujuan dan rute | Tolak pairing dan biarkan permintaan kedaluwarsa. Ubah identitas perangkat, cabut izin saat sesi aktif, dan coba reconnect. Verifikasi koneksi data berhenti bersama izin transfer. Uji mDNS dengan multicast aktif dan diblokir. Untuk dua jaringan Tailscale, uji nama MagicDNS, IP tailnet, jalur langsung dan relay, serta kondisi port ditolak. |

### Backlog sprint pertama

1. Siapkan Windows dan Mac fisik untuk prototipe dua arah serta satu mesin Linux dengan sesi GNOME dan KDE yang dapat dipilih. Inventaris endpoint tambahan untuk uji sesama OS dan uji satu pengendali dengan tiga tujuan.
2. Buat build minimal untuk dua PC. Implementasikan pairing IP manual, persetujuan lokal, satu klik dan satu ketikan, **Ambil alih**, dan pelepasan modifier ketika koneksi berhenti meneruskan paket. Catat latensi awal.
3. Buktikan drag Explorer → Finder dan Finder → Explorer dalam dua pengujian terpisah. Pada Linux, catat hasil tangkap dan penerapan input per backend. Pada BLE, rekam kemampuan central/peripheral, input dan potensi transfer file tanpa jaringan IP.
4. Uji pemasangan bersih dan status izin runtime. Akhiri sprint dengan demo yang dapat diulang, matriks kemampuan awal, dan keputusan pasangan atau fitur mana yang siap dilanjutkan ke fase 1.

## 9. Pembagian kerja antaragen

Sol memegang kontrak antarmodul, antrian kerja, integrasi, dan keputusan lulus. Setiap agen mendapat konteks terpisah berisi ID tugas, bagian dokumen yang relevan, kontrak masukan dan keluaran, file miliknya, dan bukti yang harus diserahkan. Satu file memiliki satu penulis aktif. Agen mengusulkan perubahan kontrak kepada Sol. Sol memperbarui kontrak dan memberi tahu semua agen yang bergantung padanya. Agen dapat mulai dengan data uji sesuai kontrak, lalu wajib mengikuti uji integrasi sebelum pekerjaannya dinyatakan lulus.

### Urutan dan gerbang

| Urutan | Pekerjaan | Kapan bisa dimulai | Syarat keluar |
|---|---|---|---|
| Pertama | F01 fondasi dan F02 inventaris perangkat | Sekarang, dapat berjalan paralel | Jalur build teruji, kontrak awal tersedia, dan perangkat yang tersedia serta tidak tersedia tercatat |
| Paralel awal | P01 izin kendali, P02 geometri, P03–P05 adaptor OS, P06 prototipe drag, P07 prototipe Bluetooth, P08 UI editor | Setelah kontrak masing-masing tersedia. Prototipe perangkat juga membutuhkan akses platform terkait | Bukti tiap unit atau prototipe dapat diulang. Uji simulasi dicatat terpisah dari uji perangkat |
| Penghubung pertama | N01 autentikasi dan N02 pairing, lalu I01 skenario dua PC | N01 dimulai setelah F01. I01 menunggu P01, N01, N02 dan adaptor dua platform yang lulus peran terkait | Dua PC berizin saling terhubung dan pemulihan input lulus sebelum memperluas dukungan |
| Paralel setelah fondasi | N03–N04 discovery dan rute, U01–U03 editor dan UI, C01 clipboard, T01–T03 transfer | Sesuai dependensi tiap tiket. Pengujian mandiri boleh berjalan bersamaan dengan I01 | Antarmodul memakai kontrak yang sama dan teruji pada jalur aplikasi |
| Perluasan | B01 Broadcast, D01–D03 drag dan Bluetooth, I02 integrasi MVP, I03 integrasi fitur lanjutan | Setelah pekerjaan prasyarat terkait lulus. Drag native dan BLE mengikuti bukti fase 0 | Hasil direkam per arah, fitur dan transport. Fitur tersedia sesuai bukti yang lulus |
| Terakhir | R01 paket per OS, R02 uji matriks, R03 audit rilis | Desain paket dan uji instalasi awal dapat diawali di F02. Kandidat rilis menunggu I02 atau I03 sesuai cakupan | Build distribusi, bukti perangkat, upgrade, dan keputusan rilis ditinjau bersama |

### Tiket, batas perubahan, dan bukti lulus

Nama area kode di bawah ini menjadi batas kerja. Sol mengunci nama file dan tipe data yang tepat sebelum agen mulai. **Dependensi** adalah pekerjaan yang perlu lulus untuk menyelesaikan tiket. Agen dapat mengerjakan bagian mandiri lebih awal jika batas kontraknya sudah jelas.

| ID dan pemilik | Dependensi | Cakupan | Bukti penyerahan |
|---|---|---|---|
| F01 · Sol | — | Tetapkan struktur Cargo, perintah build dan format, batas modul, tipe input, tipe monitor, pesan sesi, serta fixture awal | Build lokal dan panduan menjalankan uji dari checkout bersih |
| F02 · QA platform | — | Inventaris OS, arsitektur, adaptor BLE, izin sesi desktop, perangkat fisik, tailnet uji dan ketersediaan signing | Daftar konfigurasi yang benar-benar dapat diuji, termasuk dua endpoint untuk pasangan sesama OS |
| P01 · Core | F01 | Mesin izin kendali dengan tenggat, heartbeat, urutan input, pelepasan tombol, pengambilalihan dan pembatalan | Uji deterministik untuk timeout, duplikasi, rollover ID, perubahan target, dan balasan yang datang setelah izin berakhir |
| P02 · Geometri | F01 | Validasi posisi monitor, segmen tepi berarah, mapping titik masuk dan filter perangkat offline | Fixture tepi parsial, sudut, overlap, susunan vertikal, orientasi, dan beberapa monitor per PC |
| P03 · macOS | F01, F02 | Pemeriksaan izin Quartz, capture, injeksi, identifikasi monitor, pelepasan, dan smoke test AppKit | Build macOS, uji izin ditolak, serta klik dan ketikan yang mencapai aplikasi uji pada sesi berizin |
| P04 · Windows | F01, F02 | Adaptor Win32 capture/injeksi, DPI, penahanan lokal, klasifikasi input internal, dan kondisi UIPI | Build Windows, uji layar DPI campuran, uji sesi biasa, serta pembatasan yang terdokumentasi |
| P05a · Linux X11 | F01, F02 | Capture X11, XTest, data layar, dan pemulihan saat sesi berhenti | Uji input dan pelepasan pada sesi X11 dengan versi OS tercatat |
| P05b · Linux Wayland | F01, F02 | Portal InputCapture, RemoteDesktop dan libei. Kaitkan penghalang dengan zona dan tangani perubahan compositor | Hasil terpisah untuk pengendali dan tujuan pada GNOME serta KDE, termasuk penolakan izin dan penghentian |
| P06 · Drag native | F02 | Uji menerima data drag dan memulai drag pada tujuan. Uji tiap arah Explorer ↔ Finder secara terpisah | Rekam aplikasi dan versi OS, cara memulai, folder hasil, serta hasil batal sebelum drop. Tambahkan Linux setelah mekanisme awal terbukti |
| P07 · Bluetooth | F02 | Uji direct BLE, peran central/peripheral, traffic dua arah, mouse Bluetooth bersamaan, dan kapasitas kanal. Tetapkan ambang latensi dan laju | Pengukuran dengan jalur IP dimatikan, versi adaptor, hasil putus radio, dan batas ukuran awal |
| P08 · UI editor | F01 | Prototipe kartu monitor, pengelompokan, drag dan tombol panah, draf, status, serta fixture dari kontrak layar | Skenario UI menggunakan data uji dan instruksi reproduksi. Hasil disambungkan ke geometri nyata di U01 |
| N01 · Transport | F01 | TCP/TLS dua arah, identitas tepercaya, batas frame, sesi kendali terpisah dari koneksi data di listener yang sama | Uji koneksi sah, identitas salah, frame invalid, serta pembatasan kanal data terhadap sesi yang sah |
| N02 · Pairing | N01 | Mode pemasangan lokal, verifikasi identitas di kedua sisi, penyimpanan kredensial dan izin per arah | Uji persetujuan dua sisi, kedaluwarsa, penolakan, pencabutan, penggantian kunci, dan restart |
| N03 · Discovery | N01, N02 | Browse dan advertise mDNS, koneksi IPv4/IPv6/hostname dan penggabungan identitas setelah autentikasi | Uji discovery dan alamat manual ketika multicast diblokir |
| N04 · Tailscale | N01, N02 | Koneksi IP tailnet/MagicDNS, panduan akses port dan diagnostik rute | Uji dua jaringan, langsung/relay, port ditolak, dan pairing dengan pengguna di tujuan |
| I01 · Sol | P01, N01, N02, dua adaptor P03–P05 | Sambungkan input, penerimaan dan pelepasan pada dua PC beda OS. Skenario awal memakai alamat manual | Demo disetujui lokal. Uji cabut kabel dan kehilangan paket tanpa TCP tertutup. Setelah pemulihan, input lama ditolak |
| U01 · UI tata letak | P02, P08, satu adaptor monitor | Hubungkan pengaturan Tauri ke inti, pratinjau segmen, snap, identifikasi fisik, draf dan persistensi | Demo tiga PC dengan skala dan orientasi berbeda. Uji batal, restart, serta monitor putus dan kembali |
| U02 · UI perangkat | N02, N03 | Penyiapan izin, daftar perangkat, pairing, pilihan alamat, status fokus, dan pengambilalihan | Uji menolak izin, tampilan offline, re-pair dan perpindahan fokus |
| U03 · UI transfer dan Broadcast | B01, T02 | Pemilih grup dan mode input, status per tujuan, panel transfer, batal dan konflik | Uji partisipasi sebagian, perubahan tujuan, transfer gagal, dan pembatalan tanpa status palsu |
| C01 · Clipboard | N02, adaptor tujuan yang sesuai | Teks Unicode, nomor perubahan, pengaturan izin, jeda, pencegahan pantulan dan penerusan B → C | Uji salinan cepat, salinan lokal baru, pergantian fokus, dan pencabutan izin |
| T01 · Penyimpanan file | F01 | Manifest, nama relatif, kuota, hash, staging, penerbitan tanpa menebak nama unik, dan verifikasi resume | Uji file kosong, folder bertingkat, konflik, kuota, ruang habis, batal, dan resume tanpa merusak target |
| T02 · Transfer | T01, N01, N02 | Hubungkan penawaran, penerimaan, kanal data, progres, jeda dan resume dengan identitas penerima | Uji jalur B → C, file 1 GiB, idle timeout, batas laju, dan pencabutan saat transfer |
| T03 · Clipboard file | C01, T02 | Integrasi cache dan format file native, status **Siap ditempel**, pembersihan setelah kehilangan kepemilikan | Uji paste sebelum siap, paste ulang, pembatalan karena salinan lokal baru, dan Explorer/Finder/pengelola file Linux terpilih |
| B01 · Broadcast | P01, P02, I01 | Keanggotaan grup, pemetaan pointer, antrean per tujuan, izin terpisah, dan stop | Dua tujuan menerima input yang dipilih dan satu tujuan lambat tidak menahan yang lain. Tujuan yang pulih perlu dipilih ulang |
| D01 · Zona drop | T02 | Drop pada panel yang menyebut PC dan folder tujuan | File muncul di folder yang disebut dan sumber tetap utuh |
| D02 · Drag native | P06, P02, T02 | Sambungkan gesture fisik dan sesi drop untuk tiap pasangan yang layak | Uji folder pilihan, Escape, disconnect di tengah gesture, dan file sumber tetap utuh |
| D03 · Bluetooth | P07, P01, N02 | Bind identitas dan kanal BLE, fragmentasi dan prioritas input. Tambah teks dan file setelah C01 dan T02 | Matriks per adaptor dan fitur, BLE saja dan BLE + IP, reconnect, serta skenario radio putus saat tombol ditahan |
| I02 · Sol | I01, N03, U01, U02, C01 | Satukan jalur MVP, indikator fokus, dua tujuan, clipboard dan pemulihan | Uji kembali semua alur yang diklaim pada kandidat MVP |
| I03 · Sol | I02, N04, B01, U03, T03, D01–D03 sesuai cakupan | Integrasikan fitur lanjut dan matriks kemampuan per arah | Uji multi-PC dengan transport campuran dan target fitur yang dipilih |
| R01 · Distribusi | F02, kandidat I02/I03 | Installer Windows, paket macOS, dan paket Linux. Jalankan signing/notaris bila kredensial tersedia | Instal bersih, update, rollback, dan pairing dipertahankan pada versi saat ini |
| R02 · QA rilis | R01 | Jalankan matriks bagian 8 pada build yang akan dirilis dan catat pengukuran | Artefak berisi versi build, langkah uji dan hasil aktual per OS, per arah, dan per fitur |
| R03 · Sol | R02 | Adversarial review akhir. Cocokkan build, klaim dukungan, izin, hasil uji dan daftar keterbatasan | Setiap tiket punya hasil lulus atau blocker dengan bukti. Laporan rilis menyebut cakupan yang benar-benar didukung |

### Siklus review

1. **Penugasan.** Sol mengaktifkan tiket yang dependensi dan aksesnya tersedia. Gunakan agen yang kuat pada Rust dan concurrency untuk P01/N01, agen platform untuk P03–P07, agen antarmuka untuk P08/U01–U03, serta agen QA untuk verifikasi matriks. Pilih model berdasarkan pekerjaan dan kapasitas yang tersedia. Pekerjaan paralel memakai area file terpisah.
2. **Serah terima.** Agen melaporkan ID tiket, file yang disentuh, antarmuka yang disediakan, perintah dan keluaran pengujian, serta apa yang memerlukan perangkat lain. Beri label pada bukti simulasi, build, dan uji perangkat.
3. **Adversarial review langsung.** Saat laporan tiba, Sol membaca perubahan dan menelusuri cara fitur dipanggil, state saat gagal sebagian, race, otorisasi, interaksi OS, dan kasus regresi yang relevan. Sol mengirim temuan dengan prioritas, lokasi, perilaku yang diharapkan, dan cara memverifikasi kepada agen pemilik. Agen memperbaiki dan melapor ulang. Sol mengulang review sampai hasil memenuhi kriteria.
4. **Integrasi.** Sol memasukkan hasil hanya setelah review, menjalankan ulang uji lintas modul, dan membuka pekerjaan yang sudah bebas dependensi. Temuan lintas modul diberi satu pemilik dengan kontrak pembaruan jelas.
5. **Laporan.** Catat per tiket status `siap`, `berjalan`, `review`, `parsial`, `lulus`, atau `terblokir`. Status `lulus` memerlukan bukti sesuai tiket. Jika perangkat, izin, atau kredensial tidak tersedia, nyatakan pengujian yang masih terblokir. Klaim rilis penuh hanya setelah seluruh fitur yang diminta memiliki bukti lulus.

## 10. Status pelaksanaan dan bukti lokal

Pengujian memakai Mac Apple Silicon sesuai arahan pengguna. Loopback menggunakan soket TCP dan TLS sungguhan di satu host, dengan pencatatan efek input pada fixture. Bukti Windows dan Linux berasal dari pemeriksaan lintas target atau harness terisolasi. Pengujian fisik lintas OS, multicast LAN, tailnet dua perangkat, dan BLE menunggu lingkungan yang sesuai.

| Tiket | Status | Hasil yang tersedia | Bukti yang masih diperlukan |
|---|---|---|---|
| F01 | Lulus untuk fondasi awal | Paket Cargo, antarmuka komponen inti, dan perintah uji yang dapat diulang | Protokol pesan dan proses desktop ditetapkan saat mengintegrasikan I01 |
| F02 | Parsial | Mac arm64 terinventarisasi. Tailscale lokal berjalan. Windows dapat diperiksa silang melalui target Rust | Windows/Linux fisik, tailnet uji dua jaringan, pasangan BLE, serta identitas signing |
| P01 | Lulus untuk unit | Izin sesi, urutan event, heartbeat, penghentian dan cleanup. Uji regresi mencakup kegagalan kirim press/release | Integrasikan penjadwalan tenggat dan cleanup ke adaptor OS pada I01 |
| P02 | Lulus untuk unit | Geometri deterministik, layar offline, tepi parsial, dan monitor mirror | Sambungkan representasi layar OS dan filter per adaptor pada U01 |
| P03 | Parsial | Adaptor Quartz penerima terhubung ke runtime. Uji terisolasi memeriksa izin dan rilis hanya untuk tombol yang dikirim sesi. Prototipe capture masih listen-only | Verifikasi input pada aplikasi tujuan dengan izin aktif. Buktikan capture eksklusif dan pemulihan setelah izin berubah |
| P04 | Parsial | Adaptor penerima Win32 terhubung pada target Windows. Pemeriksaan metadata lintas target dan uji terbatas untuk HID, scroll dan rilis lulus | Jalankan build penuh pada Windows, buktikan mixed DPI, capture, pengiriman input, dan UIPI |
| P05a, P05b | Parsial | Adaptor penerima XTEST/XKB terhubung pada target Linux. Prototipe inventaris portal lulus tujuh skenario mock. Adaptor X11 menolak XWayland | Buktikan capture dan injeksi pada X11 serta kedua peran Wayland. Uji apakah server X11 yang tersendat mengganggu tenggat penghentian |
| P08 | Parsial | Editor fixture interaktif tersedia. Uji Node mencakup geometri, batas snap, dan pembatalan pointer capture | Uji interaksi langsung di browser dan integrasi inti pada U01 |
| N01 | Parsial | Mutual TLS 1.3, protokol kendali bertipe, heartbeat, penghentian yang membuang antrean, dan pengikatan kanal data ke sesi serta tawaran. Uji dua endpoint loopback lulus | Listener banyak peer serta pengujian gangguan jaringan dan input fisik |
| N02, U02 | Parsial | Panel desktop menyediakan identitas melalui penyimpanan kredensial OS, pertukaran sertifikat publik, verifikasi SHA-256 penuh, persetujuan per sesi, dan penghentian kendali | Uji penyimpanan dan pairing di ketiga OS. Tambahkan profil peer yang dapat disimpan dan dicabut |
| N03, N04 | Parsial | Aplikasi menyediakan pilihan mDNS lokal aktif sesuai pilihan pengguna dan koneksi IP/hostname. Runbook tailnet memakai alamat numerik atau MagicDNS | Uji multicast aktual dan dua perangkat Tailscale pada jalur langsung serta relay. Penemuan tetap menghasilkan alamat calon |
| T01, T02 | Parsial | Staging terisolasi, SHA-256, publikasi atomik tanpa overwrite pada Mac/Linux, dan kanal transfer terikat teruji di loopback. Resume berlaku pada transaksi dalam proses yang sama | Penawaran dan persetujuan file di UI, receiver Windows, resume setelah restart, disk penuh, serta transfer fisik |
| C01 | Parsial | Status clipboard teks melindungi salinan baru dan pilihan tujuan dari tawaran lama. Uji regresi menutup kehilangan tawaran baru dan pencabutan izin | Integrasikan clipboard OS dan transport dua arah |
| B01 | Parsial | Antrean fanout memilih tujuan berdasarkan grant, membatasi kapasitas, dan melepaskan target lambat tanpa mengirim input tertunda | Integrasikan banyak sesi desktop, pemetaan posisi per target, dan uji grup pada perangkat fisik |
| D03 | Parsial | Codec fragmen BLE membatasi panjang dan urutan, mengirim fragmen secara bertahap, dan teruji di memori | Adaptor GATT, autentikasi aplikasi, dan uji Bluetooth fisik tanpa jalur IP |
| I01 | Parsial, menunggu verifikasi fisik | Aplikasi terhubung ke runtime dan adaptor penerima. Pengendali memakai area uji yang harus tetap fokus. Uji TLS, replay, timeout, dan pelepasan pada fixture lulus | Pengiriman input nyata pada dua PC beda OS dan pengujian izin serta kegagalan jaringan |
| U01 | Parsial | Editor mendapat monitor nyata melalui IPC, menyimpan posisi kelompok lokal, dan menyediakan nomor monitor melalui overlay sementara. Perintah **Identifikasi** berhasil pada satu monitor Mac | Uji overlay pada beberapa monitor nyata, perangkat tujuan, dan perubahan monitor otomatis |
| R01 | Parsial | Bundle macOS ad-hoc lokal dapat dibuat tanpa menimpa hasil sebelumnya serta lolos pemeriksaan signature | Signing distribusi, notarization, installer Windows/Linux, dan pengujian instalasi serta upgrade |

P06, P07, dan D02 memerlukan bukti perangkat. T03, D01, U03, I02, I03, R02 dan R03 mengikuti dependensi pada bagian 9. Gerbang rilis tetap terbuka.

### Uji lokal yang dapat diulang

```sh
rtk cargo test --all-targets --locked
rtk proxy cargo clippy --all-targets --locked -- -D warnings
rtk proxy node --test prototypes/layout-editor/*.test.js
rtk proxy cargo test --locked --manifest-path desktop/Cargo.toml
rtk proxy sh prototypes/linux/test_probe.sh
rtk proxy swift build --package-path prototypes/macos
rtk proxy swift run --package-path prototypes/macos MacProbe status
rtk proxy cargo check --locked --manifest-path prototypes/windows/Cargo.toml --target x86_64-pc-windows-gnu
rtk proxy cargo test --locked --manifest-path prototypes/windows/Cargo.toml
```

Editor simulasi dapat dibuka dari `prototypes/layout-editor/index.html`. Prosedur uji native dan batasannya ada di README masing-masing prototipe.

Jalankan aplikasi desktop lokal dari folder proyek.

```sh
rtk proxy cargo run --locked --manifest-path desktop/Cargo.toml
```

Pada build lokal, **Muat ulang monitor** membaca ulang monitor yang tersedia. Seret kelompok monitor dan klik **Terapkan** untuk menyimpan posisinya pada peta Tetituts. Posisi layar di pengaturan sistem operasi diatur melalui pengaturan OS.

Pada panel **Koneksi perangkat**, kedua PC membuat atau membaca identitas lokal dan menukar sertifikat publik. Verifikasi SHA-256 penuh melalui jalur tepercaya sebelum memilih **Terima kendali** di penerima dan **Hubungkan** di pengendali. Penerima memilih alamat IP dan port yang didengarkan. Pengendali dapat memakai IP atau hostname dengan port bawaan `24832`. Kendali uji aktif saat area input pada pengendali fokus. Escape, kehilangan fokus, atau **Hentikan** mengakhiri sesi. [Prosedur Tailscale](desktop/TAILSCALE.md) · [Pembuatan bundle lokal](desktop/packaging/README.md)
