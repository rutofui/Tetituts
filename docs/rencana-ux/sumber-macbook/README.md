# Usulan UI Tetituts dari MacBook

13 Desember 2026 · [Evaluasi Tampilan Aplikasi](t3-thread://v2/71dc7d09-d394-4061-a2a6-1d8fba601533/046e6fdb-688d-43db-be6c-2f9d142713a3) · [Mockup asli](tetituts-mockup.html) · [Keputusan gabungan](../README.md)

Usulan UI tersimpan dalam percakapan T3 Code di MacBook. Tidak ditemukan dokumen rencana UI terpisah untuk sesi ini. Teks di bawah berasal dari jawaban evaluasi sebelum pembuatan mockup. Dua tautan tangkapan layar sementara di MacBook dihilangkan dan tautan panduan merek diarahkan ke sumber lokalnya. Nilai dan sasaran waktu merupakan pendapat desain, belum hasil uji pengguna.

## Verifikasi artefak

| Atribut | Nilai |
|---|---|
| Lokasi relatif terhadap proyek di MacBook | `work/tetituts-mockup.html` |
| Acuan Git kedua proyek saat pengambilan | `92f72918b298a3ce5310bfd5d62e02703a7c966e` |
| Ukuran berkas asli dan salinan | 71.372 byte |
| SHA-256 keduanya | `0f4823b1b4a6765e2a159ff9187adc747b4bdc1ebee5adf545eaf9eb50bcf478` |
| Cara pengambilan | HTML dari riwayat pembuatan di T3 Code, dicocokkan dengan ukuran serta hash berkas di disk MacBook. CSS, JavaScript, SVG dan PNG ada di dalam berkas. |

Salinan HTML ini dipertahankan apa adanya, termasuk lima menu dan simulasi perpindahan kendali saat layar diklik. Perubahan perilaku hanya ada dalam [prototipe gabungan](../mockup-ui-ux.html).

---

Menurut saya, **UI Tetituts sudah memiliki identitas visual yang kuat, tetapi belum terasa seperti aplikasi desktop premium yang benar-benar matang.** Masih ada kesan aplikasi yang dirancang dari sudut pandang pengembang.

Kalau saya beri nilai secara subjektif, **7/10**.

Saya sudah melihat tampilan dari kode terbaru dalam mode terang dan gelap, menggunakan simulasi perangkat MacBook, Mac mini, dan HYPE-R.

## Yang saya sukai

- **Identitas visualnya khas.** Kombinasi warna Linen, Clay, dan efek kaca memberikan karakter yang hangat dan mudah dikenali.
- **Dark mode terlihat elegan.** Menurut saya, tampilannya lebih menarik daripada light mode.
- **Ikon dan tipografi konsisten.** Cukup harmonis dengan karakter aplikasi macOS.
- **Monitor Layout** merupakan bagian paling menarik secara visual dan paling mencerminkan fungsi utama Tetituts.

## Yang menurut saya masih kurang

### 1. Halaman utama kurang menarik

Terlalu banyak ruang kosong, sementara informasi penting terkumpul di bagian atas.

Bahkan ketika perangkat sudah terhubung, tombol *Allow pairing* masih mendapatkan penekanan visual paling kuat. Padahal pengguna sehari-hari lebih membutuhkan informasi perangkat aktif dan kendali yang sedang berlangsung.

### 2. Terlalu banyak kartu dan tombol kapsul

Hampir semua elemen memiliki sudut membulat, bingkai, dan bayangan. Ada kartu di dalam kartu.

Akibatnya, hierarki visual kurang tegas dan beberapa bagian terasa seperti dashboard web.

### 3. Potensi visual Monitor Layout belum dimaksimalkan

Dalam simulasi ini, MacBook sedang mengendalikan HYPE-R. Namun, monitor MacBook masih mendapatkan sorotan utama. Informasi *Controlling HYPE-R* justru berada di sudut kiri bawah.

Padahal [brand guide Tetituts](../../brand/src/guide.py) sudah memiliki konsep yang lebih intuitif. Sorotan berpindah mengikuti perangkat yang menerima input.

### 4. Navigasi masih terlalu terfragmentasi

*Devices* dan *Connections* memiliki fungsi yang cukup tumpang tindih. Pengaturan clipboard juga berada di dalam *Files*, sehingga kurang mudah ditemukan.

## Kalau saya yang mendesain ulang

Saya akan mempertahankan identitas visual Tetituts, kemudian menyederhanakan struktur aplikasinya.

- **Home** — Peta monitor interaktif, perangkat terhubung, dan posisi kursor aktif.
- **Devices** — Pairing, koneksi, dan izin setiap perangkat.
- **Sharing** — Clipboard dan transfer file.
- **Broadcast** — Kendali beberapa perangkat sekaligus.
- **Settings** — Preferensi dan izin sistem.

Saya juga akan mengurangi efek bayangan, menyederhanakan kartu, serta membuat visualisasi perangkat lebih hidup.

**Saya ingin pengguna langsung memahami hubungan antarperangkatnya dalam waktu dua detik setelah membuka Tetituts.** Itulah kualitas yang menurut saya masih kurang saat ini.

Penilaian ini berdasarkan tampilan UI terbaru dengan data simulasi WebKit. Saya belum mengubah kode aplikasi apa pun.
