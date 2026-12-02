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
# Bundel uji-diri yang dibangun dengan fitur dev-hooks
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
bash desktop/packaging/tests/test-sign-notarize.sh    # sign-notarize.sh dengan stub (tanpa kredensial); lihat bagian Distribusi
bash desktop/packaging/tests/test-dist.sh             # biner/bundel distribusi tanpa kait uji; lihat bagian Distribusi
```

Di bawah orkestrator, setiap baris dijalankan lewat
`~/.claude/skills/orchestrator/jalankan-aman.sh`. Uji yang meluncurkan bundel
memakai sesi GUI: jalankan satu per satu.

# Distribusi (WS-77)

Bagian ini untuk artefak yang diedarkan, berbeda dari bundel pengembangan di atas.
Tidak ada yang diterbitkan oleh skrip di sini.

## Installer Windows x64

Pada PC Windows x64, siapkan Rust dengan toolchain MSVC x64, Visual Studio Build Tools dengan **Desktop development with C++** dan Windows SDK, serta Node.js dengan npm. [Prasyarat Tauri untuk Windows](https://v2.tauri.app/start/prerequisites/#windows)

Jalankan perintah berikut di PowerShell dari akar repo.

```powershell
Set-Location desktop
npm.cmd exec --yes --package=@tauri-apps/cli@2.13.0 --package=@tauri-apps/cli-win32-x64-msvc@2.13.0 -- tauri build --bundles nsis -- --locked
```

Ambil `Tetituts_<versi>_x64-setup.exe` dari `desktop/target/release/bundle/nsis/`. Versi untuk kedua platform ada di `desktop/Cargo.toml`. Pilihan installer Windows ada di `desktop/tauri.windows.conf.json`. Installer memasang aplikasi untuk pengguna saat ini dan mengunduh WebView2 bila diperlukan. [Opsi installer Windows Tauri](https://v2.tauri.app/distribute/windows-installer/#webview2-installation-options)

Di GitHub, buka **Actions → Installer Windows → Run workflow**. Setelah uji pemasangan dan pencopotan berhasil, unduh artefak **Tetituts-Windows-x64**, lalu ekstrak ZIP untuk mendapatkan installer.

## Rilis desktop dan pembaruan

Setiap push yang mengubah kode atau paket aplikasi di `main` menjalankan workflow **Rilis desktop**. Workflow membuat DMG untuk macOS (Apple Silicon dan Intel), installer NSIS untuk Windows x64, serta AppImage dan `.deb` untuk Linux x64.

Selama kredensial Apple belum lengkap, unduh paket uji dari **Actions → Rilis desktop → pilih run → Artifacts**. Ekstrak ZIP untuk mendapatkan installer. DMG uji ditandatangani secara ad-hoc dan izin macOS mungkin perlu diberikan lagi pada build berikutnya. Berikan izin eksekusi pada AppImage setelah mengekstrak ZIP (`chmod +x Tetituts_*.AppImage`). Mode uji menghasilkan artefak Actions tanpa tag, GitHub Release, atau pembaruan dalam aplikasi.

Setelah kredensial Apple lengkap, workflow menerbitkan rilis ke GitHub Releases setelah semua paket dan tanda tangan updater terverifikasi. Untuk pembaruan dalam aplikasi di Linux, simpan AppImage di folder yang bisa Anda tulisi dan jalankan. Pengguna `.deb` dapat mengunduh dan memasang paket baru dari GitHub Releases.

Tetituts memeriksa pembaruan saat dibuka. Jika versi baru tersedia, buka **Pengaturan → Pembaruan aplikasi** dan klik tombol **Pasang versi …**. Panel menunjukkan progres unduhan dan Tetituts dimulai ulang setelah pemasangan. Jika Tetituts mendeteksi transfer, kendali perangkat, atau siaran yang masih aktif, pemasangan ditunda dan bisa dicoba lagi setelah sesi selesai. Aktifkan **Pasang pembaruan otomatis saat aplikasi dibuka** agar Tetituts juga memasang pembaruan saat diluncurkan. Opsi ini awalnya nonaktif. Pemasangan mempertahankan profil, perangkat pasangan, dan tata letak. Untuk beralih dari build lama atau lokal, pasang rilis pertama yang mendukung pembaruan di atas versi yang terpasang.

Rilis produksi menyajikan artefak dan `latest.json` melalui GitHub Releases. Workflow memakai token bawaan GitHub Actions. Isi pengaturan Tauri berikut untuk menjalankan workflow, lalu tambahkan kredensial Apple ketika siap menerbitkan rilis produksi.

| Jenis | Nama | Isi |
| --- | --- | --- |
| Variable | `TAURI_UPDATER_PUBLIC_KEY` | Isi berkas `.pub` yang dihasilkan `tauri signer generate` |
| Secret | `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Isi kunci privat updater dan kata sandinya |
| Secret | `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` | Sertifikat Developer ID Application `.p12` dalam base64, kata sandi ekspor, dan nama identitas signing |
| Secret | `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | Akun Apple Developer, app-specific password, dan ID tim untuk notarisasi bundel |

Simpan cadangan kunci updater dan gunakan pasangan kunci serta identitas signing macOS yang sama untuk rilis selanjutnya. Tanda tangan updater memverifikasi paket dan versinya. Tanda tangan Authenticode Windows mengikuti proses distribusi Windows yang terpisah. [Updater Tauri](https://v2.tauri.app/plugin/updater/) · [Code signing macOS](https://v2.tauri.app/distribute/sign/macos/)

Versi rilis memakai mayor dan minor dari `desktop/Cargo.toml`. Nomor patch adalah patch di manifest ditambah nomor run workflow. Percobaan ulang run yang sama menggunakan versi dan commit yang sama. Saat berpindah seri, naikkan mayor atau minor di manifest dan sinkronkan `desktop/Cargo.lock`. Setelah menambahkan atau memperbaiki kredensial rilis, jalankan **Rilis desktop** dari `main` atau jalankan ulang seluruh job agar konfigurasi diperiksa lagi. Gunakan opsi **Sertakan build eksperimental Linux** pada workflow **CI** untuk pengujian Linux yang lebih luas.

## Bundel macOS

Bundel macOS lokal dibuat lewat `build-macos-app.sh` dengan tanda tangan ad-hoc atau identitas pengembangan. Pengujian rilis Developer ID mengikuti GF-DIST.

Pada build produksi, Tauri CLI membaca variabel `APPLE_*`
yang sama dan sudah menandatangani + menotarisasi `.app` sendiri. Jangan
jalankan `sign-notarize.sh` lagi pada `.app` itu (notarisasi dua kali), atau
kosongkan variabel `APPLE_*` saat bundler berjalan. `sign-notarize.sh` hanya
menangani `.app`; `.dmg` (target bundle `dmg`) perlu ditandatangani,
dinotarisasi, dan di-staple terpisah (`codesign` + `notarytool submit` +
`stapler staple` pada berkas `.dmg`).

Build distribusi selalu **tanpa** fitur `dev-hooks`:

```sh
cargo build --release --locked --manifest-path desktop/Cargo.toml   # biner: desktop/target/release/tetituts-desktop
bash desktop/packaging/tests/test-dist.sh desktop/target/release/tetituts-desktop
```

(GF-DIST Langkah 0 memakai `--release`; `test-dist.sh` tanpa argumen memeriksa
biner debug `desktop/target/debug/tetituts-desktop`.)

## sign-notarize.sh: tanda tangan Developer ID dan notarisasi

```sh
desktop/packaging/sign-notarize.sh <Tetituts.app> [--entitlements <plist>] [--dry-run]
```

Urutan: `codesign --options runtime --timestamp` (entitlements bawaan
`desktop/packaging/entitlements.plist` bila ada) → `ditto` ke zip →
`xcrun notarytool submit --wait` → `xcrun stapler staple` + `validate` →
`codesign --verify --deep --strict` → `spctl -a -vv`. Hasil notarisasi harus
berstatus `Accepted` (notarytool bisa keluar 0 untuk submission yang ditolak;
skrip memeriksa teksnya). Kredensial hanya dari lingkungan (nama sama dengan
tauri-cli); bila ada yang kosong, skrip keluar 1 dengan nama variabel yang
hilang, sebelum `codesign`/`xcrun` dipanggil. Argumen salah: keluar 2.
`--dry-run` mencetak perintah (kata sandi disamarkan `***`) tanpa menjalankan.

Sebelum `codesign` (juga pada `--dry-run`) skrip **menolak bundel dev-hooks**
(keluar 1, tanpa memanggil alat apa pun): bila ada berkas `*selftest*` di dalam
bundel, atau `strings` salah satu executable di `Contents/MacOS/` memuat pola
dari `desktop/packaging/hook-markers.txt` (sumber yang sama dengan
`test-dist.sh`). Gagal-tertutup: bila `strings` gagal (mis. Xcode CLT tidak aktif
atau lisensi belum disetujui), keluarannya tidak memuat kunci aset `/index.html`,
atau `Contents/MacOS/` tidak berisi executable, skrip juga menolak.

| Variabel | Keterangan |
|---|---|
| `APPLE_SIGNING_IDENTITY` | wajib; mis. `Developer ID Application: Nama (TEAMID)` atau SHA-1 |
| `APPLE_API_KEY`, `APPLE_API_ISSUER`, `APPLE_API_KEY_PATH` | rute kunci API App Store Connect (disarankan; tidak ada rahasia di baris perintah). Bila salah satu diisi, rute ini dipakai dan ketiganya wajib |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | rute Apple ID (kata sandi khusus-aplikasi). Skrip ini meneruskannya ke `notarytool` lewat argumen `--password`, sehingga terlihat di daftar proses selama notarisasi; di mesin bersama pilih rute kunci API (atau, di luar skrip ini, `xcrun notarytool store-credentials` + `--keychain-profile`, yang menyimpan kredensial di keychain) |

**H-DIST (langkah manusia, belum dikerjakan):** penandatanganan nyata butuh
akun Apple Developer Program dan sertifikat "Developer ID Application" di
keychain (atau kunci API). Agen tidak menjalankan skrip ini dengan kredensial
nyata. Langkah: bangun bundel distribusi, `sign-notarize.sh --dry-run` untuk
memeriksa perintah, jalankan sungguhan dengan variabel di atas, lalu lanjutkan
GF-DIST.2 (`docs/gerbang/GF-DIST.md`). Log notarisasi gagal disimpan utuh
(`xcrun notarytool log <id>`).

## test-dist.sh: biner dan bundel distribusi tanpa kait uji

```sh
bash desktop/packaging/tests/test-dist.sh [biner]           # bawaan desktop/target/debug/tetituts-desktop
TETITUTS_DEVHOOKS_BIN=<biner --features dev-hooks> bash desktop/packaging/tests/test-dist.sh
```

Membuktikan (GF-DIST.4/.5, X-DIST-NOHOOKS):

- a. `--self-test input` dan `ui` ditolak kode 2 dengan pesan "hanya tersedia
  pada build dengan fitur dev-hooks", stdout kosong, tanpa menjalankan apa pun.
- b. Variabel K-9 (`TETITUTS_SINK=record TETITUTS_RECORD_PATH TETITUTS_SOURCE=script
  TETITUTS_SCRIPT_PATH TETITUTS_LATENCY_LOG`) diabaikan: tidak ada berkas
  rekaman/log/laporan dan tidak ada `dev-hooks-active.json` (HOME, `TMPDIR`, dan
  `--profile wsdist<pid>` sementara, sehingga regresi yang mengabaikan
  `--self-test` tidak menyentuh profil/akun keyring bawaan). Catatan: HOME
  sementara TIDAK mengisolasi WebKit (`~/Library/WebKit/<nama biner>`,
  `~/Library/Caches/<nama biner>`), Keychain, atau TCC: itu sebabnya biner yang
  memuat penanda kait tidak pernah dijalankan.
  Aplikasi **tidak diluncurkan**: GUI membutuhkan sesi tampilan dan akan menulis
  identitas ke keyring login sungguhan (`device-identity-v1/<profil>`), yang tidak
  boleh dilakukan tes otomatis. Buktinya lewat biner: tidak satu pun pola di
  `desktop/packaging/hook-markers.txt` (`dev_fixtures`, `selftest_ui_report`,
  `dev-hooks-active.json`, `dev-selftest`, `tetituts-selftest`,
  `selftest.(html|js)`, dan semua variabel kait `TETITUTS_*`, mis. `_SINK`,
  `_SOURCE`, `_RECORD_PATH`, `_RECORD_DETAIL`, `_SCRIPT_PATH`, `_LATENCY_LOG`,
  `_REQUIRE_TCC`, `_CLIPBOARD`, `_CLIPBOARD_SEED`, `_CAPTURE_MAX_SECS`) ada di
  `strings` biner;
  kode yang tidak dikompilasi tidak dapat membaca variabel itu. Peluncuran GUI
  nyata dengan variabel K-9 (GF-DIST.5 penuh pada artefak terpasang) tetap
  langkah manusia di mesin bersih.
- c. `selftest.html`/`selftest.js` tidak tertanam (`build.rs` menyalin `ui/` tanpa `selftest.*`
  untuk build tanpa `dev-hooks`).
- d. Bundel dari `build-macos-app.sh` tidak memuat berkas `*selftest*`, biner di
  dalamnya bebas nama kait, dan `codesign --verify --deep --strict` lulus.

Tes memakai kontrol: bila `TETITUTS_DEVHOOKS_BIN` diberikan, pemeriksaan yang sama
**harus gagal** pada biner itu (nama kait ada); tanpa itu, kontrol dilewati
(SKIP). Biner yang memuat nama kait **tidak pernah dijalankan** (di build
dev-hooks `--self-test` menyuntik input/membuka jendela WebKit sungguhan); kontrol
hanya membaca `strings`-nya, dan harus cocok dengan setiap pola kecuali `dev-selftest`
(hanya ada di build debug). Bila `strings` gagal atau keluarannya tidak memuat
`/index.html` (kunci aset yang selalu tertanam), biner dianggap gagal dan **tidak
dijalankan**; kontrol "strings rusak" (stub `strings` yang keluar 1 atau keluar 0 tanpa keluaran, untuk `check_binary` dan
`check_bundle`, + biner palsu) membuktikannya. Catatan: `desktop/permissions/autogenerated/` (di pohon sumber)
menyimpan izin `dev_fixtures`/`selftest_ui_report` dari build dev-hooks; build
distribusi berikutnya di pohon yang sama ikut menanamnya dan test-dist.sh/
sign-notarize.sh menolaknya (hapus dua berkas `.toml` itu lalu bangun ulang).
Biner dev-hooks tidak dibangun khusus: pakai yang sudah
ada, mis. hasil `cargo build --features dev-hooks` ke direktori target terpisah,
karena membangunnya di `desktop/target` menimpa biner distribusi. Direktori target
terpisah **tidak** mencegah izin basi: `desktop/permissions/autogenerated/` ada di
pohon sumber, jadi hapus dua `.toml` itu sebelum build distribusi (lihat catatan di atas).

## Batasan Linux: libappindicator

Di Linux, `tray-icon` memuat libappindicator secara dinamis dan **panik** bila
pustakanya tidak ada (lihat catatan di `desktop/src/main.rs`, pemasangan tray).
Paket `.deb` wajib mendeklarasikan `depends: libayatana-appindicator3-1`
(konfigurasi di `desktop/tauri.conf.json`), dan AppImage harus menyertakannya;
CI Ubuntu memasangnya sebelum tes. Sampai diuji di Linux bersih (GF-DIST.3),
status paket Linux: belum diuji.

## Catatan upgrade: yang harus bertahan

Pairing bertahan saat versi N diganti N+1 hanya bila dua hal tetap: lokasi data
dan akun keyring. Keduanya diturunkan dari **identifier bundel
`local.tetituts.desktop`** (`desktop/tauri.conf.json`, `build-macos-app.sh`,
`KEYRING_SERVICE` di `desktop/src/store.rs`). **Identifier itu tidak boleh
berubah**; mengubahnya mengosongkan data dan membuat identitas baru
(peer harus dipasangkan ulang). Bila diubah suatu hari, perlu skrip migrasi dan
catatan rilis.

| Apa | Lokasi nyata | Sumber |
|---|---|---|
| Konfigurasi profil bawaan | `app_config_dir()` = `~/Library/Application Support/local.tetituts.desktop/` (macOS; padanan OS lain dari Tauri) berisi `peers.json`, `settings.json`, `layout.json` (+ `*.corrupt`, `layout.v1.bak`) | `desktop/src/store.rs` (`PEERS`, `SETTINGS`, `LAYOUT`), `runtime.rs` |
| Profil bernama | `<app_config_dir>/profiles/<profil>/` | `Profile::subdir` di `desktop/src/profile.rs` |
| Kunci privat perangkat | keyring OS, layanan `local.tetituts.desktop`, akun `device-identity-v1` (bawaan) atau `device-identity-v1/<profil>`; **bukan** berkas konfigurasi | `store.rs` (`KEYRING_SERVICE`), `profile.rs` (`KEYRING_ACCOUNT`, `keyring_account`) |
| Folder terima | `Downloads` (bawaan) atau `Downloads/Tetituts-<profil>`; boleh diubah pengguna di `settings.json` | `Profile::dirs` |
| Cache | `app_cache_dir()` (boleh hilang) | `runtime.rs` |

Instalasi harus menimpa/memperbarui aplikasi saja: jangan menghapus direktori
konfigurasi atau entri keyring saat pasang, perbarui, maupun copot. Izin macOS
(Accessibility, Input Monitoring, Jaringan Lokal) melekat pada identifier +
designated requirement: bila identitas tanda tangan N+1 berbeda dari N, izin
diminta ulang dan Keychain dapat bertanya sekali. Prosedur uji: GF-DIST.7-.8.
Status: belum diuji pada dua versi terpasang (butuh artefak bertanda tangan,
H-DIST).

## Uji manual C-4 (K-10/T-30): Reopen saat start gagal

Latar: di `desktop/src/runtime.rs` (akhir `start`) `app.manage(rt)` kini dipanggil
**setelah** `Bridge::spawn` berhasil, dan penjaga `RunEvent::Reopen` di `main.rs`
hanya menampilkan jendela bila `Rt` dikelola. Jadi saat `fail_start` menampilkan
dialog fatal (tanpa `Rt`), klik ikon Dock tidak boleh memunculkan jendela utama
yang tidak berfungsi. Hanya dibuktikan dengan membaca kode; perilaku nyata
**belum dijalankan** (langkah manusia, butuh GUI dan debugger).

1. Bangun biner debug tanpa `dev-hooks`:
   `cargo build --locked --manifest-path desktop/Cargo.toml`.
2. Bungkus dan luncurkan di bawah debugger (identitas dev agar izin stabil), mis.
   `lldb desktop/target/debug/tetituts-desktop -- --profile c4`
   (profil `c4` hanya untuk uji ini; hapus entri keyring `device-identity-v1/c4`
   sesudahnya).
3. Di lldb: `breakpoint set --name 'tetituts_desktop::runtime::start'`, `run`.
   Setelah berhenti, lanjutkan sampai tepat sebelum `.spawn()` pada jembatan
   (`breakpoint set --file runtime.rs --line <baris .spawn()>`), lalu paksa kegagalan
   dengan membuat pemanggilan mengembalikan `Err`: `thread return` pada frame
   `Bridge::spawn`, atau ubah nilai kembaliannya
   (`expr` pada register hasil) sehingga `map_err(|e| format!("thread jembatan event: {e}"))`
   terpicu. Bila tidak praktis, sementara (di cabang kerja, tidak dikomit) buat
   `Bridge::spawn` mengembalikan `Err`.
4. `continue`. Harapan: dialog fatal "Tetituts" muncul dari `fail_start`.
5. Saat dialog masih terbuka, klik ikon Tetituts di Dock.
6. **Harapan:** tidak ada jendela utama baru (tidak ada jendela tanpa event);
   dialog tetap satu-satunya; menutup dialog mengakhiri proses dengan **kode
   keluar 1** (`echo` kode keluar di lldb: `process status`, atau jalankan tanpa
   debugger dengan jalur gagal buatan dan `echo $?`).
7. Kontrol: tanpa memaksa kegagalan, klik Dock setelah jendela ditutup (hanya
   disembunyikan) harus memunculkan jendela utama kembali.

Catat hasil (lulus/gagal, versi, tanggal) di lembar GF-DIST atau papan.
