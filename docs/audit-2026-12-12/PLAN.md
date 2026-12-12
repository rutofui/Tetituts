# Rencana perbaikan Tetituts

12 Desember 2026 · Dasar keputusan [14 temuan audit](README.md) pada `2792e67` · [Bukti pengujian](VERIFICATION.md)

**Mulai dengan tiga pekerjaan paralel.** Tim engine menyatukan aturan kendali saat terkunci. Tim UI memastikan pengguna tahu izin yang dikirim dan komputer yang dipilih. Tim transfer memastikan setiap file konflik memiliki keputusan yang sah. Ketiganya dapat dikembangkan tanpa perubahan format jaringan.

Perubahan kode untuk semua paket kerja telah diterapkan di workspace. [Catatan implementasi](IMPLEMENTATION.md) memisahkan hasil verifikasi lokal dan pengujian fisik yang masih terbuka. Perkiraan awal di bawah mencakup implementasi dan tes regresi lokal oleh satu pengembang yang sudah mengenal modul.

## Tahap 1 · Lindungi keputusan pengguna

| Paket kerja | Penanggung jawab dan perkiraan | Perubahan | Syarat lulus |
|---|---|---|---|
| A · Sesi terkunci · 01 | Engine input · 1–2 hari | Turunkan satu status blokir dari kunci layar dan tidur. Pakai untuk kontrol biasa, Broadcast, dan shared pointer. Sesuaikan kontrak perilaku lama. | Tidak ada izin kontrol baru selama salah satu kondisi aktif. Bangun dan buka kunci dalam kedua urutan, termasuk kejadian ganda. Setelah keduanya selesai, permintaan biasa yang baru dapat berhasil. Tidak ada pemutaran ulang input lama. |
| B1 · Konfirmasi pairing · 02 | UI Devices · 0,5–1 hari | Simpan satu salinan izin saat pengguna menjawab. Kunci semua pilihan termasuk peran pengendali. Jelaskan bahwa **Close** menutup dialog sambil menunggu hasil. | Pemrakarsa dan penerima, klik dan keyboard menghasilkan satu permintaan per konfirmasi. Centang selalu sama dengan data yang dikirim. Galat mengembalikan fokus dan izin edit. Balasan lama tidak membuka kunci permintaan baru. |
| B2 · Identitas tujuan · 03 | UI lintas panel · 1–2 hari | Buat satu fungsi pemberi label berbasis ID. Gunakan di Devices, Files, clipboard, Broadcast, ringkasan sebelum mengirim dan nama aksesibel. Untuk benturan nama, pakai pembeda yang bisa dicocokkan di kedua komputer. | Dua komputer dengan nama dan folder sama tetap dapat dibedakan, termasuk lewat pembaca layar. Membalik urutan, menghubungkan ulang atau berpindah antara koneksi langsung dan perantara tidak mengganti ID terpilih. Jika tujuan hilang, tahan pengiriman. |
| C1 · Penyimpanan konflik · 04 | Engine transfer dan desktop · 1–2 hari | Pakai validator nama yang sama di perintah desktop dan penyimpanan. Saat mencoba ulang, proses hanya entri yang punya aksi sah. Pertahankan file lain di area sementara dan beri tahu nama yang perlu dikoreksi. | Dua konflik, satu perubahan nama ditolak dan satu diterima. Bebaskan nama lama ketika dialog terbuka. Hanya pilihan sah yang disimpan. Tidak ada file tertimpa. Entri yang ditolak masih dapat diubah atau dilewati. Ulangi di macOS dan Windows. |
| C2 · Edit terakhir · 05 | UI Files · 0,5–1 hari | Batalkan aksi per baris saat nama diubah, pertahankan fokus serta posisi kursor dan validasi ulang saat **Apply choices**. | Setelah **Rename**, **Skip**, atau **Skip all**, mengetik ulang menahan pengiriman sampai pilihan terbaru sah. Enter dan klik mengirim nama yang sama dengan ringkasan. Uji juga ketika ada pembaruan progres di tengah edit. |

**Urutan integrasi.** A berdiri sendiri. B1 dan B2 sama-sama menyentuh Devices sehingga sebaiknya digabung berurutan. C1 dan C2 bisa dimulai bersama dengan menyepakati cara melaporkan nama yang ditolak. Setelah digabung, jalankan tes sampai isi folder akhir, lalu uji ulang konfirmasi dan pemilihan tujuan pada WebView.

## Tahap 2 · Pastikan kegagalan dapat dipulihkan

| Paket kerja | Ketergantungan dan perkiraan | Hasil yang diinginkan | Tes penentu |
|---|---|---|---|
| D1 · Pemulihan pengendali · 10 | Setelah A · 1–2 hari | Bedakan perintah kembali lokal dari konfirmasi adapter. Jika pelepasan gagal, tampilkan upaya pemulihan, hentikan pengiriman baru selama keadaan belum aman, lalu pulihkan lewat upaya terbatas atau mulai ulang capture. | Paksa pelepasan gagal sekali. Selama adapter masih menahan input, persiapan restart ditolak. Setelah adapter benar-benar kembali mengamati, pemeriksaan pengendali dan izin restart berhasil. Uji kegagalan menetap dan keberhasilan normal. |
| D2 · Akhir Broadcast · 08 | Setelah A · 1–2 hari | Beri setiap percobaan identitas dan sinyal selesai eksplisit meski fokus tetap lokal. Abaikan jawaban dari percobaan lama. | Semua menolak, habis waktu, atau dihentikan sebelum ada anggota yang menerima menghasilkan mode lokal dan kesiapan restart saat tidak ada aktivitas lain. Jika satu dari dua menerima, sesi tetap hidup untuk satu itu. |
| D3 · Persiapan pembaruan · 09 | Setelah D1 dan D2 · 1–2 hari | Periksa alasan sibuk dari engine sebelum unduh dan jelaskan tindakan yang berlaku bagi pemegang serta pengikut. Pertahankan pemeriksaan akhir sebelum mengganti aplikasi. | Nol unduhan jika ada pengikut aktif. Membawa pointer kembali tanpa mengakhiri sesi tidak diklaim cukup. Setelah sesi berakhir, percobaan berikutnya berhasil. Jika sesi baru dimulai saat unduh, instalasi tetap ditolak dengan alasan spesifik. |
| E1 · Clipboard teks · 07 | Bisa berjalan paralel dengan A–C · 1–2 hari | Saat antrean menolak pesan, hentikan status pengiriman segera. Untuk pesan yang sudah masuk antrean, ikat tenggat jawaban pada sesi, tujuan dan versi. | Antrean penuh langsung menghasilkan gagal. Jawaban yang hilang berakhir sebagai belum terkonfirmasi setelah tenggat. Jawaban terlambat tidak mengubah status salinan berikutnya. Uji putus sambung dan izin dicabut tanpa mengirim ulang isi lama. |
| E2 · Hasil parsial · 06 | Setelah C1 · 1–2 hari | Pertahankan jumlah dan hasil setiap entri yang sudah final. Tampilkan sisa waktu konflik, bedakan dibatalkan pengguna dari kedaluwarsa, dan sediakan lokasi file yang tersimpan jika didukung. | Untuk satu berhasil dan satu konflik, batalkan atau majukan waktu simulasi melewati 300 detik. UI melaporkan satu tersimpan, entri lain berhenti dan alasan tepat. Isi disk cocok dengan ringkasan. Hanya area sementara yang dibersihkan. |

Jika perubahan hasil transfer memerlukan data IPC tambahan, buat contoh data untuk kondisi lama dan baru sebelum mengubah panel. Hindari menebak keberhasilan di sisi pengirim bila hanya sisi penerima yang tahu hasil akhir.

## Tahap 3 · Perjelas alur sehari-hari

| Paket kerja | Usulan dan perkiraan | Kriteria penerimaan |
|---|---|---|
| F1 · Status yang akurat · 11 | Engine dan UI · 1–2 hari. Bedakan simpan lokal, antrean, persiapan dan penawaran. Dahulukan pesan konservatif yang bisa dibuktikan tanpa mengubah protokol. | Saat tak ada tujuan, Layout hanya mengatakan tersimpan lokal. Peer yang tidak mendukung sinkronisasi tidak dihitung. Saat dua slot sibuk, transfer ketiga menampilkan *Queued*. Tidak ada tulisan menunggu penerima sebelum penawaran keluar. |
| F2 · Pintasan · 12 | UI · 0,5–1 hari. Sambungkan navigasi ke kolom atau izin yang diminta, gunakan ID dari B2. | Satu aktivasi **Connect by address** membuka formulir dengan fokus di alamat. **Manage permissions** membuka perangkat dan izin file yang benar. Jika perangkat hilang di tengah jalan, tunjukkan alasan dan arahkan fokus ke daftar. |
| F3 · Izin sesuai paket · 13 | UI dan desktop · 0,5–1 hari. Berbagi satu keputusan ketersediaan fitur untuk Settings dan System permissions. | Pada Mac tanpa BLE, tidak ada ajakan memberi izin Bluetooth. Wayland hanya bisa diaktifkan pada Linux dengan backend tersedia. Perubahan UI tidak mereset preferensi tersimpan untuk fitur lain. |
| F4 · Tampilan sempit · 14 | UI dan QA aksesibilitas · 1–2 hari. Ringkas navigasi menjadi pemilih panel bernama jelas ketika menu menyita sebagian besar tinggi jendela. Pertahankan indikator tawaran masuk. | Di 520 × 560 dan 1140 × 800, tema terang dan gelap, pembesaran 100% dan 200%, semua panel dapat dibuka lewat keyboard. Tindakan utama tidak tertutup saat mendapat fokus. **View transfer** langsung memperlihatkan tawaran terkait. Uji urutan fokus dengan VoiceOver dan Narrator. |

### Urutan informasi yang perlu diuji

[Tampilan awal saat ini](evidence/first-run.png) menempatkan izin input, pengaturan pengendali, penerimaan pairing dan dua alamat sebelum daftar perangkat terdekat. Di 520 × 560, judul daftar baru muncul mendekati batas bawah. Usulan berikut merupakan hipotesis desain. Uji dengan pengguna baru sebelum menjadikannya tata letak permanen.

| Situasi | Dahulukan | Pindahkan ke detail |
|---|---|---|
| Belum ada perangkat | Pilihan “Pair with a nearby computer” atau “Allow pairing on this computer”. Tampilkan perangkat terdekat atau hitung mundur sesuai pilihan. | Alamat manual dan penjelasan lanjutan jaringan. Izin input tetap mudah ditemukan, dengan keterangan bahwa file dapat diterima tanpa izin itu. |
| Sudah terhubung | Nama unik komputer, status koneksi, siapa yang mengendalikan dan pintasan kembali. Jika ada sesi aktif, uji ringkasan pendek yang tetap terlihat saat berpindah panel, selaras dengan [menu tray](../../desktop/src/tray.rs#L106). | Opsi pairing baru dan alamat lokal ketika tidak dibutuhkan. |
| Menunggu tindakan | Pertahankan [tawaran masuk di atas](evidence/offer.png) dan bawa fokus ke keputusan yang tepat. Beri penekanan yang sama pada konflik dengan tenggat mendekat. | Riwayat selesai dan rincian diagnostik. |

Uji tiga tugas tanpa bantuan dengan mouse dan keyboard secara terpisah. Catat keberhasilan memilih komputer yang dimaksud, jumlah perpindahan panel yang tidak perlu dan waktu sampai tindakan pertama. Bandingkan dengan revisi audit. Setiap pemilihan tujuan yang keliru perlu ditelusuri sebelum melanjutkan.

### Contoh teks antarmuka

| Kondisi | Teks Inggris yang disarankan |
|---|---|
| Izin selesai dikirim | “Waiting for Office PC to confirm. You can change permissions in Devices after pairing.” |
| Nama konflik diubah | “Select Rename to confirm the new name.” |
| Penyimpanan sebagian | “1 of 2 files saved. The remaining transfer was canceled.” |
| Penerimaan teks belum terkonfirmasi | “Office PC hasn’t confirmed receipt. Check its clipboard before sending again.” |
| Pointer masih diikuti | “Another computer is following this pointer. Turn off shared pointer before restarting.” |

## Mutu teknik dan validasi

1. **Sebelum integrasi**, ubah setiap kasus yang terulang menjadi tes regresi yang gagal di revisi audit. Untuk lint, hilangkan salinan yang tidak perlu di [tes transfer](../../src/engine/sharing/xfer.rs#L4121), lalu jalankan Clippy untuk crate inti beserta semua target. Jangan mematikan peringatan secara global.
2. **Setiap perubahan UI** menjalankan tes Node dan WebView macOS dengan data uji. Tambahkan langkah menjalankan `--self-test ui` pada pekerjaan CI macOS yang sudah membuat build `dev-hooks`. Periksa hasil per aksi termasuk galat konsol. Simpan tangkapan layar sintetis jika pemeriksaan gagal.
3. **Setelah tahap 1 dan 2**, jalankan uji awal dengan paket dari SHA yang sama pada MacBook, Mac mini, dan HYPE-R Windows jika tersedia. Catat hash paket masing-masing, versi OS, skala monitor, arah dan jalur yang benar-benar digunakan. Gunakan profil uji dan dokumen kosong. Lakukan lebih dulu melalui LAN, lalu ulangi lewat Tailscale. Buktikan kedua arah Mac ↔ Mac dan Mac ↔ Windows secara terpisah.
4. **Sebelum mengklaim dukungan**, ikuti prosedur [Mac](../gerbang/GF-MAC2.md), [Windows](../gerbang/GF-WIN.md), [keyboard](../gerbang/GF-KEY.md), [shared pointer](../gerbang/GF-POINTER.md), [LAN](../gerbang/GF-LAN.md), [Tailscale](../gerbang/GF-TS.md), [performa](../gerbang/GF-PERF.md) dan [distribusi](../gerbang/GF-DIST.md) sesuai klaim paket. Tiga komputer cukup untuk pilot, sementara GF-LAN.9 memerlukan empat. Jangan menandai seluruh matriks lulus berdasarkan pilot.

| Uji fisik prioritas | Hasil yang dicatat |
|---|---|
| Input dan perpindahan | Sepuluh kali menyeberang pulang-pergi pada DPI berbeda per arah dan jalur yang diuji. Setiap input sampai tepat sekali di tujuan, kursor kembali terlihat, tidak ada tombol tertahan. Sertakan Fn, keypad, modifier dan pintasan kembali lokal. |
| Gangguan dan pemulihan | Kunci, tidur, bangun, buka kunci, putus jaringan, sambung kembali. Tidak ada kendali saat terkunci. Target pemulihan ≤2 detik setelah penyesuaian sesuai [metode pengukuran](../gerbang/README.md#measuring-release-timing-ap). |
| Transfer dan clipboard | Teks dan file dua arah, ukuran serta SHA-256 file 1 GiB sama. Ulangi konflik campuran, pembatalan parsial, nama perangkat sama dan putus sambung saat transfer. |
| Respons dan paket | Ikuti GF-PERF untuk p95 ditambah ketidakpastian jam pada LAN kabel ≤20 ms dan ≤40 ms saat transfer 1 GiB. Uji instalasi bersih dan pembaruan dengan profil terjaga, konfirmasi izin setelah restart. |

**Keputusan setelah pilot.** Hentikan perluasan jika terjadi kendali tanpa izin, input atau file ke tujuan yang salah, penimpaan file, atau input tertahan. Simpan bukti yang disamarkan per SHA dan per arah. Perbaiki kasus yang gagal, uji ulang paket yang dihasilkan, dan perbarui hanya klaim yang memiliki bukti lengkap.
