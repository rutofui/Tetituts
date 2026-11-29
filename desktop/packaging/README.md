# Bundel macOS lokal dan identitas signing pengembangan

Skrip di folder ini membungkus executable yang sudah dibangun menjadi
`Tetituts.app` (pengenal bundel `local.tetituts.desktop`), menandatanganinya,
memasangnya ke lokasi tetap, dan meluncurkannya dengan benar untuk uji.

Izin privasi macOS (TCC: Accessibility, Input Monitoring, Jaringan Lokal,
Bluetooth) melekat pada **pengenal bundel + designated requirement** tanda
tangannya. Tanda tangan ad-hoc menghasilkan requirement berbasis `cdhash` yang
berubah tiap build, sehingga izin hilang setiap kali aplikasi dibangun ulang.
Dengan identitas self-signed "Tetituts Local Dev", requirement-nya menjadi
`identifier "local.tetituts.desktop" and certificate leaf = H"…"`, sama untuk
setiap build, sehingga izin cukup diberikan sekali.

Semua ini hanya untuk pengembangan dan uji lokal. Penandatanganan Developer ID,
entitlements, dan notarisasi untuk rilis adalah alur terpisah.

## Ringkasan skrip

| Skrip | Fungsi |
|---|---|
| `create-dev-identity.sh [--name <CN>] [--keychain <path>] [--no-trust] [--check] [--dry-run]` | Membuat identitas code signing self-signed "Tetituts Local Dev" di login keychain (langkah H-1a). Idempoten; jalankan ulang juga mengatur ulang akses `codesign` (partition list). `--keychain` harus berada di direktori milik Anda (berkasnya juga, bila sudah ada), diperiksa setelah symlink diurai apa pun ejaan path-nya (huruf besar/kecil, `//`, `/Volumes/<disk>/…`); selain itu ditolak, keluar 2 (dengan `--check` keluar 1). `--check` keluar 0/1; 2 hanya untuk argumen yang salah. |
| `build-macos-app.sh <executable> <output-dir> [--identity <nama>] [--keychain <path>] [--replace]` | Membungkus executable apa pun (aplikasi desktop, `tetituts-selftest`, probe) menjadi `<output-dir>/Tetituts.app`. Tanpa `--identity`: ad-hoc. `--identity` berupa nama dicocokkan **persis** (bukan substring) ke satu identitas code signing lalu ditandatangani dengan SHA-1-nya; 0 atau lebih dari 1 cocok → keluar 1. Boleh juga SHA-1 40 hex. Tanpa `--replace`: menolak menimpa. |
| `verify-requirement.sh <app-a> <app-b>` | Lulus bila designated requirement kedua bundel identik dan tidak memuat `cdhash`. |
| `install-dev.sh <executable\|Tetituts.app> [--identity <nama>] [--keychain <path>] [--replace]` | Memasang satu bundel ke `~/Applications/Tetituts-dev/Tetituts.app` (atau `$TETITUTS_DEV_HOME`). |
| `run-profile.sh <profil> <port> [VAR=nilai…]` | Meluncurkan bundel terpasang lewat `open -n --env …` dengan `--profile`/`--port`. |
| `selftest.sh [--expect-identity <nama> \| --allow-adhoc] [--timeout <detik>] <mode> [VAR=nilai…]` | Meluncurkan bundel terpasang dengan `--self-test <mode> --report <berkas>`, memeriksa pengenal bundel dan identitas (Authority dan `certificate leaf = H"<SHA-1>"` di designated requirement harus cocok dengan identitas bernama persis itu saat ini; `TETITUTS_KEYCHAIN=<path>` membatasi pencarian identitas ke satu keychain), lalu membaca laporan. Keluar 0 lulus, 1 ada aksi gagal, 2 prasyarat gagal, 3 laporan tidak ada/tidak valid/batas waktu, 4 ada aksi dilewati (tidak konklusif, bukan lulus). |

Di dalam bundel, executable selalu bernama `Contents/MacOS/tetituts-desktop`,
apa pun nama berkas sumbernya. `Info.plist` memuat
`NSLocalNetworkUsageDescription`, `NSBonjourServices` (`_tetituts._tcp`),
`NSBluetoothAlwaysUsageDescription`, `LSMinimumSystemVersion` 11.0, dan
`NSHighResolutionCapable`; tanpa entitlements dan tanpa hardened runtime.

**Jangan menjalankan biner di dalam bundel langsung dari terminal**
(`~/Applications/Tetituts-dev/Tetituts.app/Contents/MacOS/tetituts-desktop`).
macOS lalu mengatribusikan izin ke terminal, bukan ke Tetituts. Selalu luncurkan
lewat `open`, `run-profile.sh`, atau `selftest.sh`. Karena `open` tidak
mewariskan variabel lingkungan shell, variabel diteruskan sebagai argumen
`VAR=nilai`, yang diubah skrip menjadi `open --env VAR=nilai`.

Format laporan uji-diri (`--report`) yang dibaca `selftest.sh`:

```json
{"version": 1, "mode": "input", "actions": [
  {"name": "click", "status": "pass", "detail": "teks bebas"},
  {"name": "capture-tap", "status": "skip", "detail": "izin Input Monitoring tidak ada"}
]}
```

`status` adalah `pass`, `fail`, atau `skip`. Dengan `TETITUTS_REQUIRE_TCC=1`,
izin yang hilang ditulis sebagai `fail`, bukan `skip`.

## H-1a: membuat identitas signing (sekali, oleh Anda)

Jalankan dari root repo, di Terminal biasa (bukan lewat agen):

```sh
desktop/packaging/create-dev-identity.sh --dry-run   # lihat dulu apa yang akan dilakukan
desktop/packaging/create-dev-identity.sh
```

Skrip membuat sertifikat self-signed "Tetituts Local Dev" (RSA 2048, berlaku 10
tahun, hanya untuk code signing), mengimpornya ke **login keychain** dengan izin
akses untuk `codesign`, lalu mempercayainya untuk code signing di domain
pengguna. Keychain sistem tidak disentuh. Yang akan Anda lihat:

1. Prompt di terminal *"password to unlock …login.keychain-db"* dari
   `security set-key-partition-list`: ketik password login Mac Anda. Ini supaya
   `codesign` boleh memakai kunci tanpa dialog berulang. Hanya kunci berlabel
   "Tetituts Local Dev" yang diubah (skrip mencetak `kunci terkena = 1`); kunci
   lain di login keychain tidak disentuh. Password tidak disimpan.
2. Dialog otorisasi macOS untuk mengubah setelan trust sertifikat: masukkan
   password atau pakai Touch ID.
3. Bila saat verifikasi di akhir (atau saat build bertanda tangan pertama) muncul
   dialog *"codesign wants to access key 'Tetituts Local Dev'"*: pilih
   **Always Allow**.

Skrip idempoten: menjalankannya lagi tidak membuat sertifikat kedua, tetapi
mengulang langkah 1 (prompt password lagi) supaya akses `codesign` pasti
teratur. Bila password salah atau prompt dibatalkan, skrip berhenti dengan
pesan *"GAGAL: identitas sudah diimpor tetapi akses codesign (partition list)
belum diatur"* dan keluar 1: jalankan ulang skripnya, cukup itu. Periksa
hasilnya:

```sh
desktop/packaging/create-dev-identity.sh --check && echo siap
security find-identity -v -p codesigning     # memuat "Tetituts Local Dev"
```

`--check` hanya membaca: ia memastikan identitas ada dan dipercaya, tetapi tidak
bisa melihat partition list. Yang membuktikan akses `codesign` sudah teratur
adalah baris `kunci terkena = 1` dan "Identitas … dibuat/siap" pada run terakhir
skrip (keluar 0).

Bila ada lebih dari satu sertifikat bernama sama, skrip berhenti dan meminta
Anda menghapus duplikatnya di Keychain Access.

## H-1b: memasang bundel bertanda tangan dan memberi izin

Lakukan setelah H-1a. Pasang bundel dengan identitas tadi:

```sh
# Sebelum tetituts-selftest ada (sebelum WS-01): bungkus probe prototipe
swift build --package-path prototypes/macos
sh desktop/packaging/install-dev.sh prototypes/macos/.build/debug/MacProbe \
  --identity "Tetituts Local Dev" --replace

# Setelah WS-01: bundel uji-diri yang dibangun dengan fitur dev-hooks
sh desktop/packaging/install-dev.sh platform/macos/target/debug/tetituts-selftest \
  --identity "Tetituts Local Dev" --replace
open -n -W ~/Applications/Tetituts-dev/Tetituts.app --args request
```

Jalur MacProbe (sebelum WS-01): MacProbe hanya mengenal `status`, `capture`,
dan `self-test`, tidak pernah meminta izin, dan tidak punya `--self-test <mode>
--report`, jadi `selftest.sh` **belum** berlaku untuknya. Periksa preflight izin
atas nama bundel, tetap lewat LaunchServices:

```sh
open -n -W --stdout "$(tty)" --stderr "$(tty)" \
  ~/Applications/Tetituts-dev/Tetituts.app --args status      # Accessibility/ListenEvent/PostEvent
open -n -W --stdout "$(tty)" --stderr "$(tty)" \
  ~/Applications/Tetituts-dev/Tetituts.app --args self-test   # opsional
```

`install-dev.sh` mencetak Authority (`Tetituts Local Dev`) dan designated
requirement. Bila ia memperingatkan "ad-hoc", H-1a belum berhasil dan izin tidak
akan bertahan.

Lalu, di **Pengaturan Sistem → Privasi & Keamanan**, aktifkan Tetituts
(`~/Applications/Tetituts-dev/Tetituts.app`) di:

- **Aksesibilitas** (Accessibility): menyuntik input.
- **Pemantauan Input** (Input Monitoring): menangkap keyboard dan mouse.
- **Jaringan Lokal** (Local Network): mDNS dan koneksi LAN. Entri ini baru muncul
  setelah aplikasi pertama kali mencoba memakai jaringan lokal; setujui dialognya
  saat itu.
- Akses pasteboard, bila uji clipboard (WS-21) mencatat bahwa macOS memintanya.
- Bluetooth hanya untuk H-2 (WS-74).

Bila Tetituts belum ada di daftar Aksesibilitas atau Pemantauan Input, tambahkan
dengan tombol **+** dan pilih bundel di `~/Applications/Tetituts-dev/`.
Peluncuran pertama aplikasi desktop bertanda tangan dapat memunculkan dialog
Keychain untuk entri identitas perangkat `device-identity-v1`, karena entri itu
dibuat oleh build ad-hoc sebelumnya: pilih **Always Allow**.

Karena izin melekat pada pengenal bundel dan identitas signing, bundel berikutnya
yang dipasang dengan `--identity "Tetituts Local Dev"` mewarisi izin ini tanpa
perlu diberikan ulang. Cara memeriksa (berlaku setelah WS-01, untuk bundel
`tetituts-selftest` atau aplikasi desktop yang dibangun dengan `dev-hooks`):

```sh
sh desktop/packaging/selftest.sh input TETITUTS_REQUIRE_TCC=1
```

Hasil 0 berarti lulus. Hasil 2 berarti bundel atau identitas tidak sesuai,
termasuk bundel yang ditandatangani sertifikat lama ber-CN sama (setelah
identitas dibuat ulang): izin TCC terikat ke SHA-1 sertifikat lama, jadi pasang
ulang bundel lalu berikan izin lagi.
Hasil 1 berarti ada aksi gagal, mis. karena izin tidak ada, lihat ringkasan per
aksi. Hasil 3 berarti laporan tidak ada atau batas waktu tercapai. Hasil 4
berarti ada aksi yang dilewati.

## Aplikasi induk agen dan izin

Skrip meluncurkan bundel lewat `open`, sehingga macOS memperlakukan Tetituts
sebagai proses yang bertanggung jawab atas dirinya sendiri. Terminal atau
aplikasi agen (mis. T3 Code) **tidak** perlu izin Aksesibilitas atau Pemantauan
Input. Satu hal yang memengaruhi agen: bila `codesign` masih memunculkan dialog
akses kunci (langkah 3 H-1a belum dijawab "Always Allow"), build bertanda tangan
yang dijalankan agen akan tertahan menunggu dialog itu. Jawab dialognya sekali,
lalu ulangi build.

## Mencabut izin dan menghapus identitas

```sh
tccutil reset Accessibility local.tetituts.desktop
tccutil reset ListenEvent   local.tetituts.desktop   # Input Monitoring
tccutil reset PostEvent     local.tetituts.desktop   # posting event
security delete-identity -t -c "Tetituts Local Dev" ~/Library/Keychains/login.keychain-db
                                                      # sertifikat, kunci, dan trust settings-nya
rm -rf ~/Applications/Tetituts-dev                    # bundel terpasang
```

Izin Jaringan Lokal dan Bluetooth dicabut lewat Pengaturan Sistem → Privasi &
Keamanan.

## Uji skrip

Uji tidak menyentuh login keychain, setelan trust, atau
`~/Applications/Tetituts-dev` yang sungguhan. Uji yang memakai keychain membuat
keychain sekali-pakai dan langsung memulihkan search list keychain begitu
keychain itu dibuat (semua operasi memakai path keychain eksplisit), sehingga
uji yang dihentikan paksa tidak meninggalkan keychain uji di search list; trap
lalu menghapus keychain itu.

```sh
bash desktop/packaging/tests/test-build.sh            # bundel ad-hoc, Info.plist, --replace
bash desktop/packaging/tests/test-identity.sh         # create-dev-identity.sh (keychain sekali-pakai)
bash desktop/packaging/tests/test-launch.sh           # install-dev, run-profile, selftest (bundel palsu)
bash desktop/packaging/tests/test-identity-bundle.sh  # jalur --identity ujung-ke-ujung (identitas uji tak dipercaya)
```

Di bawah orkestrator, setiap baris dijalankan lewat
`~/.claude/skills/orchestrator/jalankan-aman.sh`. Uji yang meluncurkan bundel
memakai sesi GUI: jalankan satu per satu.
