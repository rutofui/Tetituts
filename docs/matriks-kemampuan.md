# Matriks kemampuan Tetituts

Matriks OS × peran × fitur × rute, direkonsiliasi dengan bukti akhir oleh WS-80. **Tidak ada dukungan OS, peran, fitur, atau rute yang diklaim**: tidak ada gerbang fisik yang lulus, jadi semua baris berstatus gerbang `menunggu-gerbang`. Status kode menyatakan seberapa jauh kodenya terbukti (bukan dukungan). Dukungan baru diklaim setelah gerbang penutupnya lulus (lihat [gerbang/README.md](gerbang/README.md)).

Dokumen ini dan `desktop/support-matrix.json` (dibaca UI untuk melabeli fitur yang belum terverifikasi, L-17) harus sama persis; Tabel A dibangkitkan dari JSON (lihat "Cara membangkitkan ulang"). Ubah keduanya pada commit yang sama.

## Taksonomi status

Status kode sel (Aturan klaim plan):

| Status | Arti |
|---|---|
| `terverifikasi-lokal` | Ada bukti L yang `lulus` di satu Mac. Bukan bukti perangkat nyata lintas OS. |
| `aplikasi-terkompilasi` | Aplikasi desktop untuk target itu benar-benar dibangun (CI, VM, Docker, atau cek silang dengan alat tambahan). |
| `adaptor-terkompilasi` | Bukti untuk sel ini mencakup kompilasi adaptor platform. |
| `belum dikompilasi` | Kode ada tetapi tidak ada perintah yang mengompilasinya untuk targetnya. |
| `menunggu-gerbang` | Menunggu GF-xx; selalu menyertai status di atas sampai gerbang lulus. Di matriks ini ditulis di kolom terpisah "Status gerbang" (lihat di bawah). |
| `belum dikerjakan` | Tidak ada kode. |

Status butir gerbang (di lembar hasil, bukan di matriks): `lulus`, `gagal`, `terblokir-manusia (H-n)`, `ditunda (Q-n)`, `belum dikerjakan`. Tes yang melewati dirinya bukan `lulus`.

### Format kolom status (keputusan konduktor, Perbaikan 1)

Setiap baris Tabel A dan Tabel B punya dua kolom status yang terpisah:

| Kolom | Nilai yang boleh | Siapa mengisi |
|---|---|---|
| **Status kode** | `terverifikasi-lokal`, `aplikasi-terkompilasi`, `adaptor-terkompilasi`, `belum dikompilasi`, `belum dikerjakan`; atau `—` = belum direkonsiliasi | WS-80, dengan bukti (perintah dan keluaran) di kolom Bukti |
| **Status gerbang** | `menunggu-gerbang`, atau `lulus-gerbang <ID> <YYYY-MM-DD>` | Penguji gerbang, setelah gerbang penutup lulus |

- `<ID>` = gerbang penutup baris itu persis seperti kolom "Gerbang penutup" (mis. `lulus-gerbang GF-MAC2+GF-LAN 2027-01-15`, `lulus-gerbang GF-LAN 2027-01-20`); tanggal = tanggal gerbang terakhir yang lulus di antara gerbang penutupnya.
- **Nilai setelah gerbang lulus:** Status gerbang diganti `lulus-gerbang <ID> <tanggal>`; Status kode TIDAK diubah oleh gerbang (tetap nilai rekonsiliasi terakhir WS-80); kolom Bukti ditambah jalur lembar hasil tiap gerbang penutup. `lulus-gerbang` hanya sah bila Status kode terisi dan bukan `belum dikerjakan` (tanpa kode tidak ada yang lulus).
- **Gerbang gagal:** Status gerbang tetap `menunggu-gerbang`, Bukti "GF-xx gagal <tanggal>, lembar hasil". Tidak ada nilai lain di kedua kolom (tidak ada `gagal`, `sebagian`, `batas`, atau `tidak didukung`).
- Dukungan diklaim hanya untuk baris yang Status gerbangnya `lulus-gerbang`.
- **Dua bidang di JSON (keputusan M-6, sudah diterapkan WS-80):** tiap entri `desktop/support-matrix.json` punya `code_status` dan `gate_status` (sama dengan dua kolom di atas); bidang tunggal `status` sudah tidak ada. UI membaca kedua bidang lewat `desktop/src/cmd_state.rs`: bentuk IPC `AppState.support[].status` tidak berubah dan diturunkan (`belum dikerjakan` bila `code_status` = `belum dikerjakan`, `lulus` hanya bila `gate_status` = `lulus-gerbang …`, `adaptor-terkompilasi`/`belum dikompilasi` diteruskan apa adanya = label "Belum pernah dibangun untuk OS ini", selain itu `menunggu-gerbang` = label "belum terverifikasi"). Status turunan khusus build: `tidak-ada-di-build` untuk semua sel rute `ble` bila desktop dikompilasi tanpa fitur Cargo `ble` = label "Tidak disertakan di build ini"; status ini hanya dipakai label rute `ble` (sakelar `experimental.ble` dinonaktifkan), tidak memengaruhi label fitur lain, dan bukan nilai kolom matriks (tidak ditulis ke JSON).

## Aturan

1. **Tidak ada baris berstatus lebih tinggi dari yang dapat dibuktikan.** Setiap Status kode selain `—` dan `belum dikerjakan`, dan setiap `lulus-gerbang`, harus punya bukti di kolom Bukti.
2. Status kode hanya diisi WS-80 saat rekonsiliasi, dengan bukti. Gerbang tidak mengubah Status kode; Status gerbang tetap `menunggu-gerbang` sampai GF penutup lulus.
3. **Gerbang penutup sel grid.** Sel boleh `lulus-gerbang` hanya bila kedua syarat lulus:
   - a. **Gerbang fungsi:** os `macos` → GF-MAC2, `windows` → GF-WIN, `linux` (sesi X11) → GF-X11, `linux_wayland` → GF-WL. Pengecualian: fitur `drag_native` → GF-DRAG (butir e). Sel naik hanya bila SEMUA langkah yang tercantum untuk sel itu di tabel "Sel matriks yang ditutup" runbook berstatus `lulus` menurut "Kriteria lulus" runbook itu; setiap langkah yang dirujuk tabel itu punya baris kriteria terukur.
   - b. **Gerbang rute:**
     - `lan` → GF-LAN lulus dengan sekurangnya satu perangkat ber-OS itu sebagai peserta. Peserta untuk syarat rute `lan` = perangkat yang menjalankan GF-LAN.1-.5 sebagai Perangkat 1 atau 2 dengan hasil `lulus`, dengan nilai `os` matriks yang sama (`macos`, `windows`, `linux` = sesi X11, `linux_wayland` = sesi Wayland yang diuji). Keikutsertaan hanya di GF-LAN.9 tidak dihitung. Fitur tidak diulang di GF-LAN: gerbang fungsi OS sendiri berjalan di rute `lan` (lembar hasilnya mencatat "Rute: lan"), dan itulah bukti fitur di rute `lan`.
     - `tailscale` → GF-TS lulus, dengan perangkat ber-OS itu ikut dan fitur itu diulang di GF-TS.8 dengan hasil `lulus`.
     - `ble` → GF-BLE lulus, dengan perangkat ber-OS itu ikut, fitur itu diulang di GF-BLE.10 dengan hasil `lulus`, dan adaptor BLE OS itu (`platform/ble`) terbukti di Langkah 0 GF-BLE.
   - c. **Broadcast:** sel `<os>/controller/broadcast/<route>` naik hanya bila langkah Broadcast runbook OS itu membuktikan subset: OS itu sebagai pengendali dengan sekurangnya dua tujuan (tiga perangkat), hanya anggota terpilih menerima. Tanpa perangkat ketiga langkah itu `belum dikerjakan` dan sel tidak naik.
   - d. **Wayland:** sel `linux_wayland/…` naik hanya bila GNOME **dan** KDE lulus (X-WL-GNOME, X-WL-KDE) untuk langkah sel itu; satu compositor saja tidak menaikkan sel.
   - e. **`drag_native` (satu aturan, identik dengan GF-DRAG "Sel matriks yang ditutup"):** himpunan arah sebuah OS = SEMUA baris tabel "Arah" GF-DRAG yang memuat OS itu sebagai asal atau tujuan, termasuk arah yang `belum dikerjakan` dan arah yang tidak dijadwalkan plan (`macos`: 5 arah; `windows`: 5 arah; `linux`: 5 arah). Sel `<os>/both/drag_native/lan` naik hanya bila setiap arah dalam himpunan itu berstatus `lulus` di lembar hasil GF-DRAG ber-"Rute: lan" (dan GF-LAN lulus dengan OS itu peserta). Arah yang tidak `lulus` (termasuk `belum dikerjakan` atau `gagal` karena batas OS) ditulis di kolom Bukti sel dan menahan sel. `X-DRAG-*` dan lembar GF-DRAG biasa hanya menutup sel `…/drag_native/lan`; sel `…/drag_native/tailscale` dan `…/ble` hanya naik bila blok GF-DRAG diulang di rute itu dengan lembar hasil terpisah (Rute: tailscale/ble) dan aturan yang sama terpenuhi di rute itu. Sel `linux_wayland/both/drag_native/*` tidak dapat ditutup (plan TIDAK termasuk butir 8).
4. **Batas tercatat TIDAK PERNAH menaikkan sel atau baris.** Sel/baris naik hanya bila fiturnya berfungsi menurut kriteria terukur. Batas yang ditemukan (compositor, OS, pengelola berkas, IME, UIPI, dan sejenisnya) dicatat di lembar hasil sebagai langkah `gagal` dengan catatan "batas: …" (bukan cacat P1 bila tidak ada kerusakan keadaan), ditulis di kolom Bukti, dan baris tetap `menunggu-gerbang`. Butir yang memang mengukur penanganan suatu batas (`X-WIN-UIPI`: penolakan UIPI terlapor tanpa tuts tersangkut; `X-WL-CLIPCAPS`: kemampuan yang dilaporkan tidak melebihi yang terbukti) naik karena penanganan itu berfungsi dan terukur; batas itu sendiri tetap tidak diklaim sebagai dukungan dan ditulis di Bukti.
5. Bukti lokal (satu Mac) tidak pernah menutup GF. Status `gagal` hanya untuk butir gerbang di lembar hasil; baris matriks (Tabel A dan B) tidak memakai `gagal`, melainkan tetap `menunggu-gerbang` dengan kolom Bukti "GF-xx gagal <tanggal>, lembar hasil". Tidak ada klaim parsial.
6. Tabel B memakai ID tetap dari konvensi WS-78; ID tidak ditambah tanpa persetujuan. `X-MULTI-3` ditambahkan dengan persetujuan konduktor (Perbaikan 1, 2026-11-30); `X-PERF-WIFI-TS` ditambahkan dengan persetujuan konduktor (Perbaikan 2, 2026-11-30).

## Bukti build Windows x64

Pada 1 Desember 2026, build rilis desktop untuk target `x86_64-pc-windows-msvc` menghasilkan `tetituts-desktop.exe` dan installer NSIS `Tetituts_0.1.1_x64-setup.exe`. Perintah Tauri dari direktori `desktop` adalah `tauri build --bundles nsis -- --locked`. Build menyertakan rute LAN dan Tailscale. Uji adaptor dengan `cargo test --locked --manifest-path platform/windows/Cargo.toml` di Windows menghasilkan 95 tes lulus. Verifikasi antarkomputer untuk setiap rute mengikuti gerbang pada Tabel A.

Pada Windows 11 Pro x64 (build 26300), setelah versi 0.1.0 dicopot, installer 0.1.1 berhasil mendaftarkan aplikasi dan pintasan menu Start. Aplikasi yang terpasang menampilkan nama komputer dari backend di panel Perangkat. Peluncuran dari menu Start juga berhasil dengan profil pengguna bawaan.

## Tabel A: sel grid (96)

Kolom Sel = `os/role/feature/route`. Urutan identik dengan `desktop/support-matrix.json`; Status kode = `code_status`, Status gerbang = `gate_status`. Kolom Bukti dan Gerbang penutup diturunkan dari sel oleh generator. Tabel ini dibangkitkan mekanis (lihat "Cara membangkitkan ulang"); jangan diedit dengan tangan.

Aturan pengisian Status kode (WS-80): `terverifikasi-lokal` hanya bila butir L berstatus `lulus` di Mac ini benar-benar menjalankan jalur sel itu (satu-satunya: `macos/both/file_transfer/lan`, L-10; bukti WS-60 pada commit 5f8d14d, diulang WS-80 pada pohon akhir). Bukti Docker/Xvfb dan tes adaptor palsu bukan `terverifikasi-lokal`. macOS = `aplikasi-terkompilasi` (bundel ad-hoc dibangun) kecuali rute BLE (`adaptor-terkompilasi`, aplikasi `--features ble` bukan build bawaan) dan `drag_native`. Windows x64 memiliki status `aplikasi-terkompilasi` untuk fitur yang disertakan di rute LAN dan Tailscale. Rute BLE Windows, Linux X11, dan Linux Wayland memiliki status `adaptor-terkompilasi`. `drag_native` = `belum dikerjakan` di semua OS. Bila sel ambigu dipilih status yang lebih rendah.

| Sel | Status kode | Status gerbang | Bukti | Gerbang penutup |
|---|---|---|---|---|
| `macos/controller/capture/lan` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: L-05, L-06 terblokir-manusia (H-1a, H-1b, H-3) | GF-MAC2 + GF-LAN |
| `macos/controller/capture/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: L-05, L-06 terblokir-manusia (H-1a, H-1b, H-3); L-13 hanya penguraian dan bind, lalu lintas tidak lewat tailnet | GF-MAC2 + GF-TS |
| `macos/controller/capture/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `platform/ble` macOS terkompilasi; aplikasi `--features ble` terbangun (bukan build bawaan), uji asap H-2 belum dijalankan; lapisan inti dengan tautan tiruan = catatan, bukan status sel | GF-MAC2 + GF-BLE |
| `macos/target/inject/lan` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: L-04 terblokir-manusia (H-1a, H-1b) | GF-MAC2 + GF-LAN |
| `macos/target/inject/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: L-04 terblokir-manusia (H-1a, H-1b); L-13 hanya penguraian dan bind, lalu lintas tidak lewat tailnet | GF-MAC2 + GF-TS |
| `macos/target/inject/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `platform/ble` macOS terkompilasi; aplikasi `--features ble` terbangun (bukan build bawaan), uji asap H-2 belum dijalankan; lapisan inti dengan tautan tiruan = catatan, bukan status sel | GF-MAC2 + GF-BLE |
| `macos/both/clipboard_text/lan` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: L-09 terblokir-manusia (H-1b); tes integrasi memakai clipboard memori | GF-MAC2 + GF-LAN |
| `macos/both/clipboard_text/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: L-09 terblokir-manusia (H-1b); tes integrasi memakai clipboard memori; L-13 hanya penguraian dan bind, lalu lintas tidak lewat tailnet | GF-MAC2 + GF-TS |
| `macos/both/clipboard_text/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `platform/ble` macOS terkompilasi; aplikasi `--features ble` terbangun (bukan build bawaan), uji asap H-2 belum dijalankan; lapisan inti dengan tautan tiruan = catatan, bukan status sel | GF-MAC2 + GF-BLE |
| `macos/both/clipboard_files/lan` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: L-11 terblokir-manusia (H-3, H-1b) | GF-MAC2 + GF-LAN |
| `macos/both/clipboard_files/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: L-11 terblokir-manusia (H-3, H-1b); L-13 hanya penguraian dan bind, lalu lintas tidak lewat tailnet | GF-MAC2 + GF-TS |
| `macos/both/clipboard_files/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `platform/ble` macOS terkompilasi; aplikasi `--features ble` terbangun (bukan build bawaan), uji asap H-2 belum dijalankan; lapisan inti dengan tautan tiruan = catatan, bukan status sel | GF-MAC2 + GF-BLE |
| `macos/both/file_transfer/lan` | `terverifikasi-lokal` | `menunggu-gerbang` | L-10 lulus: `engine_sharing` dan `one_gib` (SHA-256 sumber = tujuan), loopback di Mac ini (`docs/uji-lokal.md` L-10); diulang WS-80 V2 2026-12-01 (`big-transfer.sh` lulus) | GF-MAC2 + GF-LAN |
| `macos/both/file_transfer/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: L-10 lulus hanya di rute lan; L-13 hanya penguraian dan bind, lalu lintas tidak lewat tailnet | GF-MAC2 + GF-TS |
| `macos/both/file_transfer/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `platform/ble` macOS terkompilasi; aplikasi `--features ble` terbangun (bukan build bawaan), uji asap H-2 belum dijalankan; lapisan inti dengan tautan tiruan = catatan, bukan status sel | GF-MAC2 + GF-BLE |
| `macos/controller/broadcast/lan` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: L-02 lulus hanya dengan adaptor palsu | GF-MAC2 + GF-LAN |
| `macos/controller/broadcast/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: L-02 lulus hanya dengan adaptor palsu; L-13 hanya penguraian dan bind, lalu lintas tidak lewat tailnet | GF-MAC2 + GF-TS |
| `macos/controller/broadcast/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `platform/ble` macOS terkompilasi; aplikasi `--features ble` terbangun (bukan build bawaan), uji asap H-2 belum dijalankan; lapisan inti dengan tautan tiruan = catatan, bukan status sel | GF-MAC2 + GF-BLE |
| `windows/controller/capture/lan` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-LAN |
| `windows/controller/capture/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-TS |
| `windows/controller/capture/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | Cek silang adaptor Windows untuk `x86_64-pc-windows-gnu` lulus. BLE memerlukan build dengan fitur `ble`. | GF-WIN + GF-BLE |
| `windows/target/inject/lan` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-LAN |
| `windows/target/inject/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-TS |
| `windows/target/inject/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | Cek silang adaptor Windows untuk `x86_64-pc-windows-gnu` lulus. BLE memerlukan build dengan fitur `ble`. | GF-WIN + GF-BLE |
| `windows/both/clipboard_text/lan` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-LAN |
| `windows/both/clipboard_text/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-TS |
| `windows/both/clipboard_text/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | Cek silang adaptor Windows untuk `x86_64-pc-windows-gnu` lulus. BLE memerlukan build dengan fitur `ble`. | GF-WIN + GF-BLE |
| `windows/both/clipboard_files/lan` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-LAN |
| `windows/both/clipboard_files/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-TS |
| `windows/both/clipboard_files/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | Cek silang adaptor Windows untuk `x86_64-pc-windows-gnu` lulus. BLE memerlukan build dengan fitur `ble`. | GF-WIN + GF-BLE |
| `windows/both/file_transfer/lan` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-LAN |
| `windows/both/file_transfer/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-TS |
| `windows/both/file_transfer/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | Cek silang adaptor Windows untuk `x86_64-pc-windows-gnu` lulus. BLE memerlukan build dengan fitur `ble`. | GF-WIN + GF-BLE |
| `windows/controller/broadcast/lan` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-LAN |
| `windows/controller/broadcast/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-TS |
| `windows/controller/broadcast/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | Cek silang adaptor Windows untuk `x86_64-pc-windows-gnu` lulus. BLE memerlukan build dengan fitur `ble`. | GF-WIN + GF-BLE |
| `linux/controller/capture/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-LAN |
| `linux/controller/capture/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-TS |
| `linux/controller/capture/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-BLE |
| `linux/target/inject/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-LAN |
| `linux/target/inject/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-TS |
| `linux/target/inject/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-BLE |
| `linux/both/clipboard_text/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-LAN |
| `linux/both/clipboard_text/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-TS |
| `linux/both/clipboard_text/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-BLE |
| `linux/both/clipboard_files/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-LAN |
| `linux/both/clipboard_files/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-TS |
| `linux/both/clipboard_files/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-BLE |
| `linux/both/file_transfer/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-LAN |
| `linux/both/file_transfer/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-TS |
| `linux/both/file_transfer/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-BLE |
| `linux/controller/broadcast/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-LAN |
| `linux/controller/broadcast/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-TS |
| `linux/controller/broadcast/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-BLE |
| `linux_wayland/controller/capture/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-LAN |
| `linux_wayland/controller/capture/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-TS |
| `linux_wayland/controller/capture/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-BLE |
| `linux_wayland/target/inject/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-LAN |
| `linux_wayland/target/inject/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-TS |
| `linux_wayland/target/inject/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-BLE |
| `linux_wayland/both/clipboard_text/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun; clipboard hanya jalur data-control (C1), portal C2 belum dikerjakan, GNOME diharapkan mati (C3), UI melabelinya | GF-WL + GF-LAN |
| `linux_wayland/both/clipboard_text/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun; clipboard hanya jalur data-control (C1), portal C2 belum dikerjakan, GNOME diharapkan mati (C3), UI melabelinya | GF-WL + GF-TS |
| `linux_wayland/both/clipboard_text/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun; clipboard hanya jalur data-control (C1), portal C2 belum dikerjakan, GNOME diharapkan mati (C3), UI melabelinya | GF-WL + GF-BLE |
| `linux_wayland/both/clipboard_files/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun; clipboard hanya jalur data-control (C1), portal C2 belum dikerjakan, GNOME diharapkan mati (C3), UI melabelinya | GF-WL + GF-LAN |
| `linux_wayland/both/clipboard_files/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun; clipboard hanya jalur data-control (C1), portal C2 belum dikerjakan, GNOME diharapkan mati (C3), UI melabelinya | GF-WL + GF-TS |
| `linux_wayland/both/clipboard_files/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun; clipboard hanya jalur data-control (C1), portal C2 belum dikerjakan, GNOME diharapkan mati (C3), UI melabelinya | GF-WL + GF-BLE |
| `linux_wayland/both/file_transfer/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-LAN |
| `linux_wayland/both/file_transfer/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-TS |
| `linux_wayland/both/file_transfer/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-BLE |
| `linux_wayland/controller/broadcast/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-LAN |
| `linux_wayland/controller/broadcast/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-TS |
| `linux_wayland/controller/broadcast/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-BLE |
| `macos/both/drag_native/lan` | `belum dikerjakan` | `menunggu-gerbang` | WS-75 BERHENTI (Q-9 b); `platform/macos/src/drag.rs:47` kerangka, drag belum diimplementasikan | GF-DRAG + GF-LAN |
| `macos/both/drag_native/tailscale` | `belum dikerjakan` | `menunggu-gerbang` | WS-75 BERHENTI (Q-9 b); `platform/macos/src/drag.rs:47` kerangka, drag belum diimplementasikan | GF-DRAG + GF-TS |
| `macos/both/drag_native/ble` | `belum dikerjakan` | `menunggu-gerbang` | WS-75 BERHENTI (Q-9 b); `platform/macos/src/drag.rs:47` kerangka, drag belum diimplementasikan | GF-DRAG + GF-BLE |
| `windows/both/drag_native/lan` | `belum dikerjakan` | `menunggu-gerbang` | tidak ada kode; kode hanya ditulis bila spike WS-75 lanjut (Q-9 a), WS-75 BERHENTI | GF-DRAG + GF-LAN |
| `windows/both/drag_native/tailscale` | `belum dikerjakan` | `menunggu-gerbang` | tidak ada kode; kode hanya ditulis bila spike WS-75 lanjut (Q-9 a), WS-75 BERHENTI | GF-DRAG + GF-TS |
| `windows/both/drag_native/ble` | `belum dikerjakan` | `menunggu-gerbang` | tidak ada kode; kode hanya ditulis bila spike WS-75 lanjut (Q-9 a), WS-75 BERHENTI | GF-DRAG + GF-BLE |
| `linux/both/drag_native/lan` | `belum dikerjakan` | `menunggu-gerbang` | tidak ada kode; kode hanya ditulis bila spike WS-75 lanjut (Q-9 a), WS-75 BERHENTI | GF-DRAG + GF-LAN |
| `linux/both/drag_native/tailscale` | `belum dikerjakan` | `menunggu-gerbang` | tidak ada kode; kode hanya ditulis bila spike WS-75 lanjut (Q-9 a), WS-75 BERHENTI | GF-DRAG + GF-TS |
| `linux/both/drag_native/ble` | `belum dikerjakan` | `menunggu-gerbang` | tidak ada kode; kode hanya ditulis bila spike WS-75 lanjut (Q-9 a), WS-75 BERHENTI | GF-DRAG + GF-BLE |
| `linux_wayland/both/drag_native/lan` | `belum dikerjakan` | `menunggu-gerbang` | tidak ada kode; di luar lingkup plan (memakai zona drop) | — (tidak dapat ditutup: plan TIDAK termasuk butir 8) |
| `linux_wayland/both/drag_native/tailscale` | `belum dikerjakan` | `menunggu-gerbang` | tidak ada kode; di luar lingkup plan (memakai zona drop) | — (tidak dapat ditutup: plan TIDAK termasuk butir 8) |
| `linux_wayland/both/drag_native/ble` | `belum dikerjakan` | `menunggu-gerbang` | tidak ada kode; di luar lingkup plan (memakai zona drop) | — (tidak dapat ditutup: plan TIDAK termasuk butir 8) |
| `macos/both/drop_zone/lan` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: zona drop: L-10 lewat tes engine, jalur UI L-15 terblokir-manusia (H-3) | GF-MAC2 + GF-LAN |
| `macos/both/drop_zone/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: zona drop: L-10 lewat tes engine, jalur UI L-15 terblokir-manusia (H-3); L-13 hanya penguraian dan bind, lalu lintas tidak lewat tailnet | GF-MAC2 + GF-TS |
| `macos/both/drop_zone/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `platform/ble` macOS terkompilasi; aplikasi `--features ble` terbangun (bukan build bawaan), uji asap H-2 belum dijalankan; lapisan inti dengan tautan tiruan = catatan, bukan status sel | GF-MAC2 + GF-BLE |
| `windows/both/drop_zone/lan` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-LAN |
| `windows/both/drop_zone/tailscale` | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64) | GF-WIN + GF-TS |
| `windows/both/drop_zone/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | Cek silang adaptor Windows untuk `x86_64-pc-windows-gnu` lulus. BLE memerlukan build dengan fitur `ble`. | GF-WIN + GF-BLE |
| `linux/both/drop_zone/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-LAN |
| `linux/both/drop_zone/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-TS |
| `linux/both/drop_zone/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun | GF-X11 + GF-BLE |
| `linux_wayland/both/drop_zone/lan` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-LAN |
| `linux_wayland/both/drop_zone/tailscale` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-TS |
| `linux_wayland/both/drop_zone/ble` | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun | GF-WL + GF-BLE |

## Tabel B: butir di luar grid

Status gerbang semua `menunggu-gerbang` (tidak ada gerbang yang lulus). Status kode diisi WS-80 dengan aturan yang sama seperti Tabel A: butir yang netral-OS (LAN, Tailscale, PERF, MULTI) mengikuti jalur macOS yang terbukti; butir lintas OS (KEY, BLE) mengikuti OS terendah; bila ambigu dipilih yang lebih rendah. Tidak ada baris Tabel B yang `terverifikasi-lokal`: L-14 dan L-07 lulus hanya lewat loopback/SIGSTOP di satu Mac, bukan jalur baris itu (LAN kabel, kabel dicabut, paket dijatuhkan), jadi `X-PERF-P95-LAN`, `X-PERF-P95-1GIB`, `X-PERF-RELEASE-CABLE` = `aplikasi-terkompilasi` dengan angka L sebagai catatan (Perbaikan 1 WS-80, C-1). Semua `X-DRAG-*` = `belum dikerjakan`: WS-75 BERHENTI (Q-9 b), macOS hanya kerangka (`platform/macos/src/drag.rs:47`, "belum diimplementasikan"), Windows/Linux tidak punya kode drag. Q-10 (b): minimal satu arah drag native lintas OS wajib lulus GF-DRAG sebelum rilis; karena itu rilis ke orang lain tertahan. Drag native Wayland di luar lingkup plan (TIDAK termasuk butir 8; memakai zona drop).

| ID | Butir | Status kode | Status gerbang | Bukti | Gerbang penutup |
|---|---|---|---|---|---|
| `X-MAC-MULTIMON` | multi-monitor dan Retina campuran macOS | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); monitor nyata L-08 terblokir-manusia (H-3, H-1b) | GF-MAC2 |
| `X-SLEEPLOCK-macos` | sleep, lock, layar terkunci macOS: pelepasan input dan pulih | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); sleep/lock nyata belum dijalankan | GF-MAC2 |
| `X-SLEEPLOCK-windows` | sleep, lock, layar terkunci Windows (termasuk Modern Standby): pelepasan input dan pulih | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64). Pengujian fisik menunggu GF-WIN. | GF-WIN |
| `X-SLEEPLOCK-linux` | sleep, lock, layar terkunci Linux X11: pelepasan input dan pulih | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check` x86_64-unknown-linux-gnu bersih; Xvfb tanpa logind, jalur logind hanya terkompilasi | GF-X11 |
| `X-SLEEPLOCK-linux_wayland` | sleep, lock, layar terkunci Linux Wayland: pelepasan input dan pulih | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; belum ada compositor | GF-WL |
| `X-WIN-DPI` | DPI campuran Windows | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64). Pengujian fisik menunggu GF-WIN. | GF-WIN |
| `X-WIN-UIPI` | UIPI (jendela admin) Windows: penolakan terlapor, tanpa tuts tersangkut (input ke jendela admin sendiri tidak diklaim) | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64). Pengujian fisik menunggu GF-WIN. | GF-WIN |
| `X-WIN-RECEIVER` | penerima file Windows (nama/path/ACL) | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Build rilis Windows x64](#bukti-build-windows-x64). Pengujian fisik menunggu GF-WIN. | GF-WIN |
| `X-WL-GNOME` | Wayland GNOME kedua peran | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib Docker tanpa compositor; clipboard GNOME diharapkan mati (C3, portal C2 belum dikerjakan) | GF-WL |
| `X-WL-KDE` | Wayland KDE kedua peran | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; 135 tes lib Docker tanpa compositor | GF-WL |
| `X-WL-CLIPCAPS` | pelaporan kemampuan clipboard compositor (dilaporkan tidak melebihi terbukti) | `adaptor-terkompilasi` | `menunggu-gerbang` | `cargo check --features wayland` bersih; hanya jalur data-control (C1), portal C2 belum dikerjakan | GF-WL |
| `X-LAN-MDNS` | mDNS di LAN nyata | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); L-12 terblokir-manusia (H-1b), dua instans mDNS nyata belum | GF-LAN |
| `X-LAN-MCAST-BLOCKED` | multicast diblokir, IP/hostname manual | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); IP/hostname manual diuji lewat tes (L-12 parsial) | GF-LAN |
| `X-LAN-CABLE` | cabut kabel / putus jaringan: pelepasan + pulih | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); L-07 lulus dengan SIGSTOP, bukan kabel dicabut | GF-LAN |
| `X-MULTI-3` | 1 pengendali + ≥ 3 tujuan fisik: fokus A → B → C → D lewat tepi, clipboard dan file B → C lewat hub, Broadcast ke subset, satu tujuan lambat/putus | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); L-02 lulus 1 pengendali + 3 tujuan hanya dalam-proses dengan adaptor palsu (`docs/uji-lokal.md` L-02), bukan 3 perangkat fisik | GF-LAN |
| `X-TS-MAGICDNS` | MagicDNS | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); L-13 hanya penguraian `tailscale status --json`, tanpa lalu lintas tailnet | GF-TS |
| `X-TS-IP` | IP tailnet | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); L-13 penguraian dan bind pada IP tailnet Mac ini, lalu lintas tidak lewat tailnet | GF-TS |
| `X-TS-DIRECT` | jalur direct | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); tidak ada bukti dua perangkat pada tailnet | GF-TS |
| `X-TS-RELAY` | jalur relay (DERP / peer-relay) | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); tidak ada bukti dua perangkat pada tailnet | GF-TS |
| `X-TS-PORT-DENIED` | port ditolak (grants/firewall), diagnostik benar | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); diagnostik rute diuji tanpa tailnet nyata | GF-TS |
| `X-LEASE-SLOW-TS` | parameter lease rute lambat diukur di Tailscale relay | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); "lambat" hanya disimulasikan (L-02), belum diukur di relay Tailscale | GF-TS |
| `X-BLE-NOIP` | Bluetooth tanpa IP: pairing, input, teks, file sampai batas | `adaptor-terkompilasi` | `menunggu-gerbang` | `platform/ble` cek silang bersih; lapisan inti lulus dengan tautan tiruan (bukan radio); uji asap macOS H-2 belum | GF-BLE |
| `X-BLE-PLUS-IP` | BLE + IP bersamaan (pemilihan rute) | `adaptor-terkompilasi` | `menunggu-gerbang` | `platform/ble` cek silang bersih; pemilihan rute diuji dengan tautan tiruan; uji asap H-2 belum | GF-BLE |
| `X-LEASE-SLOW-BLE` | parameter lease rute lambat diukur di BLE | `adaptor-terkompilasi` | `menunggu-gerbang` | `platform/ble` cek silang bersih; parameter diuji dengan tautan tiruan, belum diukur di radio | GF-BLE |
| `X-PERF-P95-LAN` | p95 ≤ 20 ms LAN kabel | `aplikasi-terkompilasi` | `menunggu-gerbang` | catatan: L-14 lulus di loopback satu Mac, p95 0,7 ms (WS-80 V2, debug; ambang L-14 5 ms); bukan LAN kabel, jadi bukan `terverifikasi-lokal` | GF-PERF |
| `X-PERF-P95-1GIB` | p95 ≤ 40 ms saat transfer 1 GiB | `aplikasi-terkompilasi` | `menunggu-gerbang` | catatan: L-14 `--under-load` lulus di loopback, 60000 event, p95 0,2 ms, maks 13,8 ms saat transfer 1 GiB (WS-80 V2; ambang L-14 10 ms); bukan LAN kabel | GF-PERF |
| `X-PERF-RELEASE-CABLE` | pelepasan ≤ 2 s saat kabel dicabut atau paket dijatuhkan (dua arah dan satu arah) | `aplikasi-terkompilasi` | `menunggu-gerbang` | catatan: L-07 lulus dengan SIGSTOP, `freeze.sh` sekali (WS-80 V2): lepas 468,3 ms, kembali lokal 894,2 ms (batas 2000 ms); bukan kabel dicabut atau paket dijatuhkan | GF-PERF |
| `X-PERF-SLOW-ROUTE` | latensi input di rute lambat saat pesan besar mengalir | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); rute lambat hanya disimulasikan (L-02, tautan BLE tiruan di WS-74), tanpa jalur nyata | GF-PERF |
| `X-PERF-WIFI-TS` | latensi input di Wi-Fi (satu AP) dan Tailscale direct: ambang p95 tertulis pemilik produk sebelum run, p95 + ε ≤ ambang pada kedua jalur, nol `seq` hilang/ganda, nol `expired` | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel macOS ad-hoc WS-80 V2 dibangun (exe `e404f3b5…`; selftest ui 26/0/0 hanya WS-60, build lama); L-14 hanya loopback, tanpa Wi-Fi atau Tailscale direct | GF-PERF (GF-PERF.6) |
| `X-KEY-LAYOUT` | karakter mengikuti layout tujuan, layout berbeda | `adaptor-terkompilasi` | `menunggu-gerbang` | Aplikasi Windows x64 dan adaptor Linux terkompilasi. Pengujian tata letak lintas OS menunggu GF-KEY. | GF-KEY |
| `X-KEY-IME` | IME | `adaptor-terkompilasi` | `menunggu-gerbang` | lintas OS: tidak ada uji IME | GF-KEY |
| `X-KEY-DEADKEY` | dead key | `adaptor-terkompilasi` | `menunggu-gerbang` | lintas OS: tidak ada uji dead key | GF-KEY |
| `X-KEY-ALTGR` | AltGr | `adaptor-terkompilasi` | `menunggu-gerbang` | lintas OS: tidak ada uji AltGr | GF-KEY |
| `X-KEY-CTRLCMD` | tukar Ctrl/Cmd per tujuan | `adaptor-terkompilasi` | `menunggu-gerbang` | lintas OS: tukar Ctrl/Cmd hanya teruji tingkat unit | GF-KEY |
| `X-DRAG-macos-macos` | drag native macos → macos | `belum dikerjakan` | `menunggu-gerbang` | WS-75 BERHENTI (Q-9 b); `platform/macos/src/drag.rs:47` kerangka (drag belum diimplementasikan) | GF-DRAG |
| `X-DRAG-macos-windows` | drag native macos → windows | `belum dikerjakan` | `menunggu-gerbang` | WS-75 BERHENTI (Q-9 b); `platform/macos/src/drag.rs:47` kerangka (drag belum diimplementasikan) | GF-DRAG |
| `X-DRAG-macos-linux` | drag native macos → linux | `belum dikerjakan` | `menunggu-gerbang` | WS-75 BERHENTI (Q-9 b); `platform/macos/src/drag.rs:47` kerangka (drag belum diimplementasikan) | GF-DRAG |
| `X-DRAG-windows-macos` | drag native windows → macos | `belum dikerjakan` | `menunggu-gerbang` | WS-75 BERHENTI (Q-9 b); tidak ada kode drag asal windows | GF-DRAG |
| `X-DRAG-windows-windows` | drag native windows → windows | `belum dikerjakan` | `menunggu-gerbang` | WS-75 BERHENTI (Q-9 b); tidak ada kode drag asal windows | GF-DRAG |
| `X-DRAG-windows-linux` | drag native windows → linux | `belum dikerjakan` | `menunggu-gerbang` | WS-75 BERHENTI (Q-9 b); tidak ada kode drag asal windows | GF-DRAG |
| `X-DRAG-linux-macos` | drag native linux → macos | `belum dikerjakan` | `menunggu-gerbang` | WS-75 BERHENTI (Q-9 b); tidak ada kode drag asal linux | GF-DRAG |
| `X-DRAG-linux-windows` | drag native linux → windows | `belum dikerjakan` | `menunggu-gerbang` | WS-75 BERHENTI (Q-9 b); tidak ada kode drag asal linux | GF-DRAG |
| `X-DRAG-linux-linux` | drag native linux → linux | `belum dikerjakan` | `menunggu-gerbang` | WS-75 BERHENTI (Q-9 b); tidak ada kode drag asal linux | GF-DRAG |
| `X-DIST-WIN` | installer Windows bertanda tangan | `aplikasi-terkompilasi` | `menunggu-gerbang` | [Installer NSIS x64](#bukti-build-windows-x64) tersedia untuk pemasangan per pengguna. Penandatanganan Authenticode menunggu H-DIST. | GF-DIST |
| `X-DIST-MAC` | macOS Developer ID + notarization | `aplikasi-terkompilasi` | `menunggu-gerbang` | bundel ad-hoc `desktop/packaging/build-macos-app.sh`; `sign-notarize.sh` dan `tests/test-sign-notarize.sh` ALL PASS (tanpa Developer ID); notarisasi H-DIST belum | GF-DIST |
| `X-DIST-LINUX` | paket Linux | `belum dikompilasi` | `menunggu-gerbang` | konfigurasi bundler Tauri tertulis, belum pernah dijalankan; aplikasi Linux belum dibangun; CI (`.github/workflows/ci.yml`) hanya workflow_dispatch, belum pernah dijalankan | GF-DIST |
| `X-DIST-UPGRADE` | upgrade mempertahankan pairing | `belum dikompilasi` | `menunggu-gerbang` | tidak ada artefak dua versi bertanda tangan; hanya `install-dev.sh --replace` (dev) | GF-DIST |
| `X-DIST-NOHOOKS` | build distribusi tanpa kait uji (`dev-hooks`) | `aplikasi-terkompilasi` | `menunggu-gerbang` | bukti lokal parsial: `desktop/packaging/tests/test-dist.sh` ALL PASS pada build tanpa `dev-hooks` (nama kait tidak ada di biner, `--self-test` ditolak); GF-DIST.4/.5 pada artefak distribusi belum | GF-DIST |

## Cara membangkitkan ulang

Dari akar repo; `jq` dipakai agar tidak ada salah ketik. Filter di bawah (simpan sebagai `gen.jq`) membaca kedua bidang `code_status` dan `gate_status` dan menghasilkan isi Tabel A (96 baris), termasuk kolom Bukti dan Gerbang penutup:

```sh
jq -r -f gen.jq desktop/support-matrix.json
```

```jq
def drag: if .os=="macos" then "WS-75 BERHENTI (Q-9 b); `platform/macos/src/drag.rs:47` kerangka, drag belum diimplementasikan"
  elif .os=="linux_wayland" then "tidak ada kode; di luar lingkup plan (memakai zona drop)"
  else "tidak ada kode; kode hanya ditulis bila spike WS-75 lanjut (Q-9 a), WS-75 BERHENTI" end;
def macfeat: if .feature=="capture" then "L-05, L-06 terblokir-manusia (H-1a, H-1b, H-3)"
  elif .feature=="inject" then "L-04 terblokir-manusia (H-1a, H-1b)"
  elif .feature=="clipboard_text" then "L-09 terblokir-manusia (H-1b); tes integrasi memakai clipboard memori"
  elif .feature=="clipboard_files" then "L-11 terblokir-manusia (H-3, H-1b)"
  elif .feature=="broadcast" then "L-02 lulus hanya dengan adaptor palsu"
  elif .feature=="file_transfer" then "L-10 lulus hanya di rute lan"
  else "zona drop: L-10 lewat tes engine, jalur UI L-15 terblokir-manusia (H-3)" end;
def bukti:
  if .feature=="drag_native" then drag
  elif .code_status=="terverifikasi-lokal" then "L-10 lulus: `engine_sharing` dan `one_gib` (SHA-256 sumber = tujuan), loopback di Mac ini (`docs/uji-lokal.md` L-10); diulang WS-80 V2 2026-12-01 (`big-transfer.sh` lulus)"
  elif .os=="macos" and .route=="ble" then "`platform/ble` macOS terkompilasi; aplikasi `--features ble` terbangun (bukan build bawaan), uji asap H-2 belum dijalankan; lapisan inti dengan tautan tiruan = catatan, bukan status sel"
  elif .os=="macos" then "bundel ad-hoc WS-80 V2 dibangun (exe sha256 `e404f3b5…`, `docs/laporan-akhir.md`; selftest ui 26/0/0 hanya WS-60, build lama); jalur sel belum dijalankan nyata di Mac ini: " + macfeat + (if .route=="tailscale" then "; L-13 hanya penguraian dan bind, lalu lintas tidak lewat tailnet" else "" end)
  elif .os=="windows" and .route=="ble" then "Cek silang adaptor Windows untuk `x86_64-pc-windows-gnu` lulus. BLE memerlukan build dengan fitur `ble`."
  elif .os=="windows" then "[Build rilis Windows x64](#bukti-build-windows-x64)"
  elif .os=="linux" then "`cargo check` x86_64-unknown-linux-gnu bersih; uji Xvfb di Docker lulus (132 tes, 0 gagal, WS-80 2026-12-01; bukan bukti L di Mac ini); aplikasi Linux belum dibangun"
  else "`cargo check --features wayland` bersih; 135 tes lib di Docker tanpa compositor; aplikasi Linux belum dibangun" + (if .feature|startswith("clipboard") then "; clipboard hanya jalur data-control (C1), portal C2 belum dikerjakan, GNOME diharapkan mati (C3), UI melabelinya" else "" end) end;
def gate: (if .os=="macos" then "GF-MAC2" elif .os=="windows" then "GF-WIN" elif .os=="linux" then "GF-X11" else "GF-WL" end) as $f
  | (if .feature=="drag_native" then "GF-DRAG" else $f end) + " + " + (if .route=="lan" then "GF-LAN" elif .route=="tailscale" then "GF-TS" else "GF-BLE" end);
.[] | "| `\(.os)/\(.role)/\(.feature)/\(.route)` | `\(.code_status)` | `\(.gate_status)` | \(bukti) | \(if .os=="linux_wayland" and .feature=="drag_native" then "— (tidak dapat ditutup: plan TIDAK termasuk butir 8)" else gate end) |"
```

Pemeriksaan kesamaan (kosong = cocok):

```sh
jq -r '.[] | "\(.code_status) \(.gate_status)"' desktop/support-matrix.json | sort | uniq -c
grep -c '^| `[a-z_]*/[a-z]*/[a-z_]*/[a-z]*` |' docs/matriks-kemampuan.md   # 96
diff <(jq -r -f gen.jq desktop/support-matrix.json) <(grep '^| `[a-z_]*/[a-z]*/[a-z_]*/[a-z]*` |' docs/matriks-kemampuan.md)   # kosong
```
