# GF-DIST: installer bertanda tangan, notarization, paket Linux, upgrade, build tanpa kait uji

Status gerbang: belum dijalankan (tidak ada perangkat). Jangan ubah status sel matriks dari bukti lokal.

## Tujuan

Membuktikan pada mesin bersih bahwa artefak distribusi yang sebenarnya (bukan bundel uji lokal) dapat dipasang dan dijalankan: installer Windows bertanda tangan, bundel macOS bertanda tangan Developer ID dan ternotarisasi, paket Linux, upgrade yang mempertahankan pairing, dan build distribusi tanpa kait uji `dev-hooks`. Kriteria sumber: `BUILDING_PLAN.md` bagian 7-8 dan plan WS-77. Plan menyatakan tidak ada yang diterbitkan; bundel lokal dengan identitas "Tetituts Local Dev" (`desktop/packaging/README.md`) hanya untuk uji lokal dan bukan bukti gerbang ini.

## Perangkat dan prasyarat

- Mesin bersih (VM atau perangkat tanpa Tetituts, tanpa toolchain pengembangan) untuk tiap target: Windows (versi dicatat), macOS (versi dicatat; kunci/akun terpisah dari identitas dev), Linux (distribusi dan versi dicatat; paket deb dan AppImage).
- Kredensial signing adalah langkah manusia dan syarat awal; plan belum memberi ID H-n untuknya, jadi jangan menulis nomor H yang dikarang. Tanpa kredensial, butir terkait `terblokir-manusia` dan dicatat apa yang kurang:
  - Windows: sertifikat code signing (Authenticode) dan cara menandatangani; format dan penyimpanan kunci menurut penyedia.
  - macOS: identitas "Developer ID Application" dari program pengembang Apple, kredensial notarization (`notarytool`), dan entitlements. Notarization butuh jaringan ke layanan Apple.
  - Linux: tidak ada tanda tangan wajib di plan; bila paket ditandatangani, catat kunci dan cara verifikasi.
- Skrip signing dan notarization milik WS-77 (`desktop/packaging/**`, membaca kredensial dari lingkungan dan berhenti dengan pesan jelas bila kosong) beserta konfigurasi bundler Tauri (`desktop/tauri.conf.json`) harus sudah ada. Status WS-77 dan nama skrip: rujuk `desktop/packaging/README.md`; nama tidak dikarang di sini. Bila bundler belum pernah dijalankan (plan WS-77 sub-tugas 6), catat apa adanya.
- Konfigurasi distribusi dibangun tanpa fitur `dev-hooks` (bawaan Cargo mati, `Cargo.toml:28`, `desktop/Cargo.toml:27`).
- Dua versi artefak berurutan (N dan N+1) untuk langkah upgrade, keduanya bertanda tangan identitas yang sama.
- Untuk GF-DIST.8 (satu perangkat lain yang sudah dipasangkan untuk memeriksa peer tetap online): perangkat kedua dengan build apa pun yang kompatibel (ALPN kendali `tetituts/control/2`).

## Langkah 0: bangun dan luncurkan

Untuk tiap target, di mesin build target itu (CI/VM/perangkat), bukan dari Mac pengembang untuk target lain:

1. Bangun biner distribusi: `cargo build --release --locked --manifest-path desktop/Cargo.toml` (tanpa `--features dev-hooks`), lalu jalankan bundler/skrip packaging WS-77 untuk target itu.
2. Salin artefak yang dihasilkan ke mesin bersih (jangan memakai pohon sumber di mesin bersih). Pasang dengan cara yang dipakai pengguna akhir (installer NSIS, seret `.app` / buka `.dmg`, `dpkg -i`/`apt install ./x.deb`, `chmod +x` AppImage).
3. Luncurkan aplikasi. Pastikan adaptor native terpilih: menunggu WS-40/WS-77; belum ada diagnostik adaptor di plan, jadi nama flag tidak dikarang. Catat apa yang tampil (label dukungan `AppState.support`; fungsi capture/injeksi dasar di jendela uji) dan hasil gerbang fungsi OS terkait. Bila tidak dapat dibuktikan, tulis "tidak dapat dibuktikan".
4. Catat: nama dan hash SHA-256 artefak, versi, ukuran, OS mesin bersih.

## Langkah uji

- **GF-DIST.1 Windows: tanda tangan.** Pada artefak installer dan biner terpasang: `signtool verify /pa /v <berkas>` (atau `Get-AuthenticodeSignature`). Harapan: valid, rantai sertifikat sampai akar tepercaya, ada cap waktu (timestamp). Pasang di Windows bersih; periksa SmartScreen/peringatan penerbit tidak menyebut "penerbit tidak dikenal" (catat apa yang tampil, jangan mengklik melewati peringatan tanpa mencatat). Pasang, luncurkan, copot pemasangan: tidak meninggalkan proses/layanan.
- **GF-DIST.2 macOS: tanda tangan, notarization, Gatekeeper.** Pada `.app`/`.dmg` hasil: `codesign --verify --deep --strict --verbose=2 <app>`; `codesign -dv --verbose=4 <app>` menunjukkan Authority "Developer ID Application" (bukan "Tetituts Local Dev", bukan ad-hoc, tidak ada `cdhash`-only requirement); `xcrun stapler validate <app>`; `spctl -a -vv -t exec <app>` menunjukkan "accepted ... source=Notarized Developer ID". Unduh artefak lewat jalur yang menambahkan atribut karantina (mis. dari berkas yang diunduh), buka di Mac bersih: harapan tidak ada peringatan "tidak dapat diverifikasi". Catat identitas tanda tangan dan ID submisi notarization (`notarytool` log).
- **GF-DIST.3 Linux: paket.** Pasang `.deb` di Debian/Ubuntu bersih dan jalankan AppImage di sistem bersih (dependensi runtime yang kurang dicatat). Harapan: terpasang tanpa galat dependensi yang tak terdokumentasi, aplikasi berjalan (X11 dan/atau Wayland sesuai gerbang fungsi terkait), ikon dan entri menu ada, copot pemasangan membersihkan berkas paket tanpa menghapus data pengguna. Catat versi paket, `dpkg -I`/`dpkg -c` (isi), dan kunci verifikasi bila ada.
- **GF-DIST.4 bundel/artefak tidak memuat kait uji.** Di tiap artefak: tidak ada berkas `tetituts-selftest`; `strings`/`grep -a` pada biner utama tidak memuat nama variabel K-9 yang dipakai kode kait (`TETITUTS_SINK`, `TETITUTS_SOURCE`, `TETITUTS_LATENCY_LOG`, `TETITUTS_REQUIRE_TCC`) sebagai pembacaan aktif (catat temuan; kemunculan sebagai teks mati diperiksa dengan tes biner di GF-DIST.5, bukan dihitung gagal otomatis).
- **GF-DIST.5 perilaku tanpa kait uji.** Luncurkan biner terpasang dengan variabel K-9 diatur (`TETITUTS_SINK=record TETITUTS_RECORD_PATH=<berkas> TETITUTS_SOURCE=script TETITUTS_LATENCY_LOG=<berkas>`) dan dengan `--self-test input`. Harapan (K-9/WS-77 sub-tugas 3): variabel diabaikan (tidak ada berkas rekaman/log terbentuk, sink tetap native); `--self-test` ditolak; tidak ada `dev-hooks-active.json` di direktori profil; perintah `dev_fixtures` tidak terdaftar. Sertakan pemeriksaan bahwa instans yang berjalan masih berfungsi normal.
- **GF-DIST.6 data pengguna tidak ikut artefak.** Artefak tidak memuat identitas, peers, atau kunci privat; identitas dibuat baru saat peluncuran pertama dan kunci privat berada di keyring OS (`device-identity-v1`, `desktop/src/profile.rs:18`), bukan di berkas konfigurasi.
- **GF-DIST.7 pairing pertama.** Di mesin bersih, pasangkan dengan perangkat kedua (kode 6 digit). Catat fingerprint perangkat (tampil di aplikasi) dan isi direktori konfigurasi aplikasi (`app_config_dir`, `desktop/src/main.rs:63`): `peers.json`, `settings.json`, `layout.json`. Tidak ada rahasia pada berkas itu.
- **GF-DIST.8 upgrade mempertahankan pairing.** Dengan versi N terpasang dan dipasangkan (GF-DIST.7), pasang versi N+1 DI ATAS (installer/paket/menimpa `.app`), tanpa mencopot dan tanpa menghapus data. Harapan: fingerprint perangkat sama; peer tetap ada dan online tanpa pairing ulang; pengaturan (nama, port, folder terima, chord) tetap; tata letak tetap; tidak ada dialog Keychain baru yang tak terduga (bila ada, catat: dialog sekali setelah ganti identitas signing diharapkan hanya bila identitas berbeda, `plan` "Rencana rollout"); izin OS yang diberikan (macOS: Accessibility, Input Monitoring, Jaringan Lokal) tetap berlaku bila identitas tanda tangan sama. Berkas konfigurasi bila versinya tak dikenal disalin ke `.bak` dan tidak ditimpa diam-diam (catat bila terjadi). Copot dan pasang ulang: tanpa hapus data, identitas dan peer tetap (keyring tidak ikut terhapus).
- **GF-DIST.9 uji fungsional asap pada hasil pasang.** Pada tiap artefak terpasang: luncurkan, tray muncul, mulai/hentikan kendali di area uji dengan perangkat kedua, tutup jendela (aplikasi tetap di tray), keluar dari tray. Bukan pengganti gerbang fungsi OS.

## Nilai yang dicatat

| Nilai | Satuan/format | Langkah |
|---|---|---|
| Nama, versi, SHA-256, ukuran artefak per target | teks | 0 |
| Mesin bersih: OS+versi | teks | 0 |
| Keluaran verifikasi tanda tangan (signtool/codesign/spctl/stapler) | teks | GF-DIST.1-.2 |
| Identitas penandatangan, ID notarization | teks | GF-DIST.2 |
| Hasil pemasangan/pencopotan Linux, dependensi | teks | GF-DIST.3 |
| Daftar berkas kait uji yang ditemukan (harus kosong) | teks | GF-DIST.4 |
| Hasil variabel K-9 dan `--self-test` pada biner distribusi | diabaikan/ditolak: ya/tidak | GF-DIST.5 |
| Fingerprint sebelum dan sesudah upgrade; peer online; pengaturan | teks | GF-DIST.7-.8 |

## Kriteria lulus

1. X-DIST-WIN: GF-DIST.1 valid, bercap waktu, dipasang di Windows bersih tanpa peringatan penerbit tak dikenal.
2. X-DIST-MAC: GF-DIST.2: `codesign` valid, Authority Developer ID, notarization diterima dan di-staple, `spctl` menerima, dan terbuka di Mac bersih dengan atribut karantina tanpa peringatan.
3. X-DIST-LINUX: GF-DIST.3 terpasang dan berjalan di sistem bersih untuk setiap format yang diklaim.
4. X-DIST-UPGRADE: GF-DIST.8: fingerprint sama, peer tetap tanpa pairing ulang, pengaturan tetap, di semua target yang diklaim.
5. X-DIST-NOHOOKS: GF-DIST.4-.5 pada semua artefak: nol berkas kait uji; variabel K-9 diabaikan; `--self-test` ditolak; tidak ada `dev-hooks-active.json`.
Bundel lokal bertanda tangan identitas dev, uji pada Mac pengembang, atau tes otomatis tidak dihitung.

## Sel matriks yang ditutup

Tidak ada sel grid yang ditutup gerbang ini. Butir Tabel B: X-DIST-WIN (GF-DIST.1), X-DIST-MAC (GF-DIST.2), X-DIST-LINUX (GF-DIST.3), X-DIST-UPGRADE (GF-DIST.8), X-DIST-NOHOOKS (GF-DIST.4-.5). Rujuk `docs/matriks-kemampuan.md`. Catatan klaim: rilis ke orang lain juga bergantung pada Q-10 dan gerbang lain (DS-F); lulus GF-DIST saja tidak menyatakan produk siap rilis.

## Bila gagal

Catat artefak (hash), langkah, keluaran verifikasi penuh, dan log; butir `gagal` (tanpa klaim parsial). Kredensial/akun yang belum ada: `terblokir-manusia` dengan rincian yang kurang, bukan `gagal`. Kegagalan notarization: simpan log `notarytool` lengkap. Bila kait uji ditemukan di artefak distribusi, itu cacat konfigurasi build (butir lembar hasil X-DIST-NOHOOKS `gagal`; baris matriks tetap `menunggu-gerbang` dengan Bukti "GF-DIST gagal <tanggal>"); artefak itu tidak boleh diedarkan.

## Lembar hasil

```
Tanggal:                Commit:               Penguji:
Target     : Windows | macOS | Linux(deb) | Linux(AppImage)   (coret yang tidak diuji)
Mesin bersih: OS+versi:                         Artefak N: nama/versi/SHA-256:     Artefak N+1:
Kredensial tersedia? (Windows cert / Developer ID / notarytool):     Bila tidak: terblokir-manusia, kurang:
GF-DIST.1 : verifikasi=        cap waktu=      peringatan=
GF-DIST.2 : codesign=     Authority=     stapler=     spctl=     notarization id=     karantina=
GF-DIST.3 : paket=    dependensi=    jalan=    copot=
GF-DIST.4 : berkas kait uji ditemukan:         GF-DIST.5 : K-9 diabaikan?  --self-test ditolak?  dev-hooks-active.json ada?
GF-DIST.6 :     GF-DIST.7 : fingerprint=
GF-DIST.8 : fingerprint sama?  peer online tanpa pairing ulang?  pengaturan tetap?  dialog Keychain?  izin OS tetap?
GF-DIST.9 :
Butir Tabel B: X-DIST-WIN=  X-DIST-MAC=  X-DIST-LINUX=  X-DIST-UPGRADE=  X-DIST-NOHOOKS=
```
