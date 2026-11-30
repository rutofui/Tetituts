# Daftar periksa manual L-05 dan L-06

Untuk manusia. Dua butir ini butuh tuts fisik, izin macOS, dan sesi GUI, jadi
agen tidak dapat menjalankannya. Dijalankan di WS-60 sebagai langkah **H-3**.
Skrip pemeriksa prasyarat: `platform/macos/tests/input_manual_l05_l06.sh`
(hanya membaca).

- **L-05**: capture macOS nyata dalam mode tahan (suppress). Input fisik tidak
  sampai ke aplikasi lokal, sampai ke perekam profil `b`, modifier kiri/kanan
  benar, chord darurat dan watchdog mengembalikan input, dan perpindahan saat
  menahan huruf ditunda sampai huruf dilepas.
- **L-06**: rantai penuh capture (profil `a`) → TLS → injeksi (profil `b`)
  mengetik ke TextEdit tepat satu kali per tuts.

## Prasyarat

Centang semua sebelum mulai. Jalankan skrip pemeriksa untuk prasyarat yang bisa
diperiksa otomatis.

- [ ] **H-1a**: identitas signing "Tetituts Local Dev" ada. Dibuat sekali
      dengan `desktop/packaging/create-dev-identity.sh` di Terminal biasa.
      Cek: `security find-identity -v -p codesigning` memuat "Tetituts Local Dev".
- [ ] **H-1b**: bundel terpasang di `~/Applications/Tetituts-dev/Tetituts.app`
      dengan identitas di atas, pengenal `local.tetituts.desktop`:
      `sh desktop/packaging/install-dev.sh <executable> --identity "Tetituts Local Dev" --replace`.
      Install-dev tidak boleh mencetak peringatan "ad-hoc".
- [ ] **H-1b (manusia)**: `local.tetituts.desktop` diberi izin di Pengaturan
      Sistem → Privasi & Keamanan: **Aksesibilitas** dan **Pemantauan Input**.
      Skrip tidak bisa memeriksanya tanpa memicu dialog izin.
- [ ] Kunci GUI (D-22) dipegang: tidak ada uji lain yang memakai sesi GUI
      saat ini.
- [ ] Runtime desktop dari WS-30 dan WS-40 sudah ada dan dibangun dengan
      `dev-hooks`. Profil `a` dan `b` bisa dijalankan.
- [ ] Mac ini punya TextEdit dan izin Accessibility/Input Monitoring yang
      aktif untuk bundel tersebut.

## L-05: suppress, perekam, chord, watchdog, tahan-huruf-lintas-tepi

Persiapan: dua profil dijalankan dari root repo. Port diganti sesuai rencana uji.

```sh
sh desktop/packaging/run-profile.sh a <port-a> TETITUTS_SINK=record TETITUTS_RECORD_PATH=<rekaman-a> TETITUTS_RECORD_DETAIL=1 TETITUTS_CAPTURE_MAX_SECS=20 TETITUTS_REQUIRE_TCC=1
sh desktop/packaging/run-profile.sh b <port-b> TETITUTS_SINK=record TETITUTS_RECORD_PATH=<rekaman-b> TETITUTS_RECORD_DETAIL=1 TETITUTS_CAPTURE_MAX_SECS=20 TETITUTS_REQUIRE_TCC=1
sh platform/macos/tests/input_manual_l05_l06.sh <dir-profil-a> <dir-profil-b>
```

Hasil yang diharapkan persiapan: skrip keluar 0. Berkas `dev-hooks-active.json`
ada di kedua direktori profil. `TETITUTS_REQUIRE_TCC=1` membuat izin yang
hilang menjadi gagal, bukan dilewati.

1. [ ] Buka TextEdit, dokumen baru kosong, jadi aplikasi depan di Mac ini.
   Hasil: TextEdit menerima fokus.
2. [ ] Masuk ke kendali profil `b` dari profil `a`.
      Syarat sekali jalan: profil `a` dan `b` sudah dipasangkan (pairing) dan di
      tata letak profil `a` layar `b` diletakkan menempel di tepi KANAN layar
      Mac ini (D-09, lintas tepi cara pointer teramati). Lepaskan semua tuts dan
      tombol (router menunda perpindahan selama ada yang tertahan, `any_held`).
      Lalu dorong kursor melewati tepi kanan layar. Nama menu/tombol UI untuk
      pairing dan tata letak mengikuti WS-40/WS-50; WS-60 memeriksa ulang teksnya
      sebelum H-3. Hasil: kursor lokal berhenti di tepi dan disembunyikan, capture
      pada `a` masuk mode Suppress.
3. [ ] Tekan dan lepas `a`, `b`, `c` dengan jari, satu per satu. Hasil: TextEdit
      tidak menerima huruf apa pun. Perekam `b` mencatat tekan dan lepas untuk
      tiap huruf, dengan kode tuts (`TETITUTS_RECORD_DETAIL=1`).
4. [ ] Modifier kiri dan kanan. Tekan Shift kiri lalu `a`, lalu Shift kanan lalu
      `a`. Ulangi untuk Control, Option, dan Command, kiri dan kanan. Hasil:
      perekam `b` mencatat kode tuts modifier yang benar untuk sisi kiri dan
      kanan. TextEdit tidak menerima apa pun.
5. [ ] Chord darurat (bawaan **Ctrl+Option+Shift+Escape**). Tekan chord. Hasil:
      input kembali ke lokal. Tekan `x`: TextEdit menerima `x`, dan perekam `b`
      tidak mencatat `x`.
6. [ ] Watchdog. Kembali ke Suppress (ulangi langkah 2). Jangan tekan chord.
      Catat waktu mulai Suppress. Setiap 2 detik tekan `q` lalu lihat TextEdit.
      Hasil: input kembali ke lokal tepat sekitar 20 detik sejak Suppress dimulai.
      Sebelum itu, `q` tidak sampai ke TextEdit.
7. [ ] Tahan huruf lalu lintas tepi. Kembali ke Suppress. Tahan `h` secara fisik,
      lalu gerakkan pointer ke tepi layar menuju `b` selama `h` masih ditahan.
      Hasil yang diharapkan:
      - perpindahan fokus **ditunda** sampai `h` dilepas;
      - setelah `h` dilepas, TextEdit (lokal) menerima pasangan tekan dan lepas
        `h` yang utuh, tanpa tekan yang terpotong atau lepas yang hilang;
      - perekam `b` menerima perpindahan setelah pelepasan, bukan sebelumnya.
8. [ ] Tidak ada tuts tersangkut. Setelah langkah 7, tekan dan lepas tiap
      modifier sekali. Hasil: tidak ada modifier yang masih terkirim atau
      tertahan di sisi mana pun.

Kriteria lulus L-05: semua langkah 3 sampai 8 memberi hasil yang diharapkan.
Bukti: berkas rekaman `<rekaman-b>` dan `<rekaman-a>`, dengan catatan waktu dan
jumlah tuts.

## L-06: rantai keyboard ke TextEdit

Persiapan: profil `a` dan `b` sudah berjalan seperti L-05. TextEdit dokumen baru
kosong, dan jendelanya menjadi target injeksi profil `b` di Mac ini.

1. [ ] Mulai kendali ke `b` dari `a` (langkah yang sama dengan L-05 langkah 2).
      Hasil: capture pada `a` masuk Suppress dan pengetikan diteruskan ke `b`.
2. [ ] Ketik deretan uji tepat sekali per tuts: `abcdefghijklmnopqrstuvwxyz`,
      lalu `0123456789`, lalu `.,;'/-=`. Hasil: TextEdit memuat deretan yang
      sama. Tidak ada huruf yang hilang atau ganda. Jumlah karakter sama dengan
      jumlah tuts yang ditekan.
3. [ ] Huruf kapital dengan Shift. Tekan Shift kiri atau kanan lalu `a`, lalu
      `z`. Hasil: `A` dan `Z`, sekali masing-masing.
4. [ ] Tahan-ulang. Tahan `k` sekitar 1 detik secara fisik. Hasil: TextEdit
      menampilkan `k` berulang seperti pengetikan biasa (hasil ulang otomatis),
      tanpa karakter ganda di luar ulang itu.
5. [ ] Modifier kiri dan kanan dengan huruf yang sama, misalnya Option+`e`
      kemudian `e` (aksen). Hasil: karakter yang dihasilkan sama dengan
      pengetikan lokal, dan tidak ada karakter tambahan.
6. [ ] Hitung. Bandingkan jumlah karakter di TextEdit (Edit → Pilih Semua, lihat
      jumlah kata/karakter) dengan jumlah tuts di perekam `a` (tekan) untuk
      tuts yang diteruskan. Hasil: sama, dan setiap tuts terkirim tepat satu kali.
7. [ ] Simpan salinan TextEdit sebagai bukti, lalu tutup tanpa menyimpan jika
      tidak perlu.

Kriteria lulus L-06: langkah 2 sampai 6 benar. Tidak ada tuts ganda, hilang,
atau tersangkut.

## Jalan keluar darurat

- **Chord** Ctrl+Option+Shift+Escape mengembalikan input ke lokal dan
  menghentikan Suppress. Ini jalan pertama.
- **Watchdog** `TETITUTS_CAPTURE_MAX_SECS=20` mengembalikan input ke lokal
  setelah 20 detik sejak Suppress dimulai, tanpa tindakan manusia.
- **Menutup aplikasi**: setelah input kembali lokal, keluar dari tiap profil
  lewat menu Tetituts → Keluar (atau tray, bila sudah ada). Jika profil tidak
  merespons, paksa berhenti dari Monitor Aktivitas dan catat di hasil. Setelah
  paksa berhenti, tekan dan lepas tiap modifier secara fisik untuk memastikan
  tidak ada tuts tersangkut.
- Jika tuts tersangkut dan chord tidak bekerja, hentikan uji. Catat sebagai
  **gagal P1** (kehilangan atau tersangkutnya input) dan jangan lanjut.

## Mencatat hasil

Salin tabel ini ke laporan atau ke `docs/uji-lokal.md` (WS-60). Satu baris per
butir.

| Butir | Langkah | Lulus / Gagal / Terblokir | Catatan (angka, waktu) | Path rekaman |
|---|---|---|---|---|
| L-05 | 1 sampai 8 | | | |
| L-06 | 1 sampai 7 | | | |

Aturan:
- Butir yang langkahnya tidak dijalankan ditulis `terblokir-manusia`, bukan
  lulus.
- Catat hash bundel yang diuji (`shasum -a 256` pada executable di dalam bundel)
  dan waktu uji.
- Gagal berarti tiket untuk pemilik berkas dengan prioritas P1 sampai P3 sesuai
  WS-60 sub-tugas 10.
