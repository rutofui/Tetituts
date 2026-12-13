# Keputusan desain Tetituts

[Rencana implementasi](README.md) · [Teks usulan MacBook](sumber-macbook/README.md) · [Mockup asli](sumber-macbook/tetituts-mockup.html) · [Mockup gabungan](mockup-ui-ux.html) · [Alur lengkap](ALUR.md) · [Validasi](VALIDASI.md)

**Pertanyaan utama saat membuka aplikasi adalah “Kalau saya mengetik sekarang, komputer mana yang menerima?”** Pertanyaan kedua adalah “Bagaimana saya kembali?” Jadikan kedua jawaban terlihat bersamaan, termasuk saat pengguna mengatur perangkat, berbagi berkas atau membuka Settings.

## Dari usulan UI ke keputusan produk

| Gagasan dari MacBook | Keputusan gabungan | Alasan dan cara mengujinya |
|---|---|---|
| Peta di Home, koneksi dan izin di Devices | Pertahankan kedua nama sebagai pilihan berdampingan di Workspace. Sharing, Broadcast dan Settings tetap sejajar dengan Workspace. | Peta dan daftar mewakili perangkat yang sama. Ukur apakah peserta menemukan *Add device* dan izin tanpa petunjuk pada U1, U3 dan U4. Jika berkali-kali terlewat, uji kembali lima menu dengan tugas yang sama. |
| Perangkat yang menerima input tampak paling menonjol | Pertahankan ilustrasi dan garis Clay. Tambahkan penanda lokal yang menetap dan baris sesi dengan cara kembali yang sesuai. | Arah kendali pada [versi acuan](bukti/dua-arah-kendali.png) berpotensi membingungkan. U6 mengukur pengenalan setelah paparan dua detik. U2 mengukur pemulihan secara terpisah. |
| Klik ilustrasi langsung memindahkan kendali di mockup asli | Klik, Enter atau Spasi memilih perangkat. Tampilkan rincian dan *Control {name}* bila sah. Seret dan tombol arah hanya ada di editor. | Pengguna bisa memeriksa status tanpa memindahkan ketikan. Uji V5 menghitung permintaan kendali. Perpindahan melalui tepi yang sudah diatur tetap tersedia. |
| Status *Syncing with…* dan penerima berkas otomatis di mockup asli | Nama penerima teks menyatakan cakupan izin. Pisahkan arah masuk, jeda dan hasil kirim. Pengguna memilih tujuan berkas secara eksplisit di setiap tinjauan baru. | [Izin tulis dapat tidak tersedia](bukti/clipboard-tanpa-izin.png) meski fitur aktif. U4 dan U5 menguji pemahaman izin dan salah tujuan. |
| Kode pairing, pengaturan perangkat dan izin sistem | Gabungkan kode, pilihan fungsi, ringkasan dan satu konfirmasi per pihak. Pertahankan rute bantuan OS sesuai tugas. | U3 dan A1–A5 memeriksa *Files only*, penolakan, tenggat dan izin yang benar pada dua sisi. |
| Broadcast terpisah dengan pilihan input | Mulai dari daftar kosong. Tinjau tujuan dan jenis input, lalu bedakan jumlah diminta dan jumlah aktif. | Koneksi belum membuktikan keanggotaan sesi. Uji B1–B2 dan V2 untuk penerima parsial, perubahan izin dan penghentian. |

Keputusan ini adalah rekomendasi untuk diuji. Arsip mencatat usulan asal. Untuk implementasi, gunakan [aturan sesi dan tindakan](ALUR.md#aturan-sesi-dan-tindakan) serta [kriteria penerimaan](VALIDASI.md#matriks-penerimaan) ketika simulasi menyederhanakan perilaku produk.

## Cara mencoba prototipe

Buka [HTML gabungan](mockup-ui-ux.html) secara lokal. Seluruh nama, kode, folder, berkas dan status merupakan contoh. Pilih *Demo* untuk mengganti skenario. Setiap pergantian skenario mengembalikan data contoh ke kondisi awal skenario itu. Gunakan ikon matahari atau *Settings → Appearance* untuk tema terang.

| Coba | Perhatikan |
|---|---|
| Pilih Mac mini ketika HYPE-R menerima input. Lanjutkan dengan *Control Mac mini*. | Garis tetap di HYPE-R saat memeriksa. Garis baru berpindah setelah tombol kendali diaktifkan. |
| *Demo → Controlled by Mac mini*. Buka Sharing, lalu *Take back control*. | MacBook Pro tetap komputer lokal sekaligus penerima. Pemulihan dapat dilakukan dari halaman lain. |
| Bandingkan *Shared pointer on Mac mini* dengan *Pointer location unknown*. | Pada kondisi pertama *Bring pointer here* mempertahankan mode bersama. Pada kondisi kedua tidak ada klaim lokasi atau sorotan. |
| *Arrange displays*, pindahkan layar dengan panah, buka Sharing dan kembali. Coba *Cancel* lalu ulangi dengan *Apply*. | Draf bertahan ketika berganti halaman. Hanya susunan yang diterapkan yang bertahan setelah editor ditutup. |
| *Devices → Add device → Pair*. Pilih *Files only*. Coba *Codes differ*, kemudian ulangi dengan *Codes match*. | Penolakan tidak membuat pasangan. Setelah persetujuan, Studio PC bisa dipilih untuk kiriman contoh tanpa menambahkan akses clipboard, kendali atau Broadcast. |
| *Demo → Clipboard paused*, tinjau izin Mac mini, lalu buka Sharing dan lanjutkan. Tekan *Send files*. | Jeda menonaktifkan pengiriman teks. Tombol kirim berkas menunggu pemilihan tujuan, terlepas dari tujuan kendali. |
| *Demo → Partial Broadcast*, lalu buka Broadcast. | Yang aktif hanya HYPE-R, meski dua tujuan dipilih. Sesi keyboard tidak menggambar kursor mouse. *Stop Broadcast* tetap terlihat. |

**Batas prototipe.** Seluruh tindakan bersifat lokal dan sementara. Persetujuan lawan, hasil kendali dan perubahan izin memakai data simulasi. Contoh memakai satu layar per komputer dan editor urutan horizontal. Ikon pointer bersifat simbolis. Alur pengguna tanpa pasangan, geometri 2D, cakupan penuh enam izin, negosiasi antarkomputer, konflik berkas, jaringan, tray dan izin sistem nyata mengikuti [spesifikasi alur](ALUR.md). Prototipe tidak membaca clipboard, berkas pribadi, layar atau perangkat jaringan.

## Penanda pada peta

| Makna | Tampilan | Data dan aturan |
|---|---|---|
| Komputer ini | Nama dan *This Mac* atau *This PC* menetap | Identitas lokal dari `me.id`. Pertahankan saat pengguna mengendalikan komputer lain atau menerima input. |
| Penerima input | Garis utuh di tepi ilustrasi, label dan ringkasan sesi | Turunkan dari `controlled_by`, `pointer_on` dan `focus` sesuai urutan di [ALUR](ALUR.md#aturan-sesi-dan-tindakan). Perbarui berdasarkan laporan engine. |
| Pengendali | Keterangan peran di rincian atau pesan *Controlled by…* | Peran `me.controller` menjelaskan kemampuan. Peran itu sendiri tidak membuktikan tujuan input. |
| Pilihan pengguna | Nama bergaris bawah dan rincian, status aksesibel `aria-pressed` | ID perangkat yang dipilih. Jangan mengganti sorotan penerima atau menulis profil saat pilihan berubah. |
| Fokus keyboard | Garis luar putus-putus dengan jarak dari bingkai, terlihat pada kedua tema | Ikuti elemen yang benar-benar berfokus. Pulihkan fokus dengan ID setelah pembaruan. |
| Tersambung atau luring | Titik dan teks *Connected* pada koneksi hidup, *Offline* dengan ilustrasi redup saat luring | Tampilkan aksi koneksi atau perbaikan yang tepat. Jangan jadikan warna satu-satunya pembeda. |

Bila ada beberapa layar, pakai geometri aktif untuk menggambar kelompok. Satu ID komputer cukup untuk menandai kelompok penerima. Menyorot satu monitor secara khusus memerlukan identitas monitor yang dapat dipercaya. Hindari animasi mengikuti kursor nyata. Dalam kasus hanya keyboard yang disiarkan, tampilkan label *Keyboard* tanpa kursor.

## Sistem visual dan pekerjaan teknik

**P3 · Navigasi dan komponen.** Gunakan [panduan merek](../brand/src/guide.py) dan [gaya dasar](../../desktop/ui/style/base.css). Pertahankan font sistem dan ikon garis. Gunakan satu bidang utama untuk peta, pemisah tipis untuk kelompok tindakan dan ruang kosong untuk menunjukkan hubungan. Batasi bayangan pada lapisan yang benar-benar mengambang. Pertahankan bilah judul dan kontrol jendela asli OS dalam produk. Tombol *Demo* hanya untuk prototipe.

| Peran | Terang | Gelap |
|---|---|---|
| Latar dan teks dasar | Linen `#F3EFE9` dan Ink `#292623` | Charcoal `#252321` dan Linen `#F3EFE9` |
| Garis dan teks penerima | Deep Clay `#805540` | Pale Clay `#E2BDA7` |
| Koneksi aktif | Muted Blue `#456579` | Biru terang `#A8C2D0` dari mockup |
| Aksi paling penting | Soft Clay `#C79C87` dengan teks Ink | Pale Clay dengan teks Ink |

Utamakan satu aksi utama per tampilan. Saat ada sesi, dahulukan pemulihan. Bila belum ada pasangan, dahulukan penambahan perangkat. Pada modal, fokus dan aksi utama pindah ke keputusan yang diminta. Pertahankan pintasan pemulihan dan tray. Periksa kontras hasil komposisi aktual mengikuti [pemeriksaan aksesibilitas](VALIDASI.md#pemeriksaan-aksesibilitas).

**P4 · Peta dan rincian.** Pisahkan penanda penerima, misalnya `data-receiving`, dari `data-badge="pengendali"` di [layout.css](../../desktop/ui/style/layout.css). Di [layout.js](../../desktop/ui/panels/layout.js), perbarui kunci perubahan `bSig`, label aksesibel dan status saat penerima berganti meski peran pengendali tetap. Gunakan ID untuk mempertahankan elemen yang tidak berubah. Status sesi, daftar dan peta membaca fungsi penentu penerima yang sama. Jangan menggambar ulang semua ilustrasi karena progres transfer.

Gambar monitor netral bila jenis sasis tidak tersedia. Nama dan OS tidak cukup untuk menyimpulkan bentuk laptop atau monitor. Gunakan aset lokal ringan dan bidang dekoratif sintetis. Jangan mengambil wallpaper atau tangkapan layar pengguna. Pertahankan rasio layar, tepi sambungan, orientasi dan area interaksi dari [geometri](../../desktop/ui/lib/geometry.js). Batasi transisi hingga 320 ms sesuai panduan merek, tanpa menunda status. Matikan gerakan dekoratif bila pengguna memilih pengurangan gerakan.

**P5–P7 · Konsistensi.** Gunakan pola baris, status, izin dan pemulihan yang sama di pairing, Sharing, Broadcast dan Settings. Pertahankan navigasi saat lebar berubah. Saat area peta tidak memadai, sediakan daftar dengan tindakan yang sama. Uji label panjang dan identitas ganda. Pada Windows dan Linux gunakan simbol tombol serta bantuan OS setempat. Verifikasi visual, fokus dan pengumuman status sesuai [V1–V5](VALIDASI.md#regresi-visual) dan [X1–X3](VALIDASI.md#berbagi-dan-pengaturan).
