# Matriks kemampuan Tetituts

Struktur matriks OS × peran × fitur × rute. Isi awal belum memuat bukti apa pun: **tidak ada dukungan OS, peran, fitur, atau rute yang diklaim**. Dukungan baru diklaim setelah gerbang penutupnya lulus (lihat [gerbang/README.md](gerbang/README.md)).

Dokumen ini dan `desktop/support-matrix.json` (dibaca UI untuk melabeli fitur yang belum terverifikasi, L-17) harus sama persis. WS-80 yang merekonsiliasi keduanya dengan bukti akhir; sebelum itu, tidak ada yang mengubah salah satunya sendiri-sendiri.

## Taksonomi status

Status kode sel (Aturan klaim plan):

| Status | Arti |
|---|---|
| `terverifikasi-lokal` | Ada bukti L yang `lulus` di satu Mac. Bukan bukti perangkat nyata lintas OS. |
| `aplikasi-terkompilasi` | Aplikasi desktop untuk target itu benar-benar dibangun (CI, VM, Docker, atau cek silang dengan alat tambahan). |
| `adaptor-terkompilasi` | Paket platform lulus `cargo check` lintas target; aplikasi untuk target itu belum pernah dibangun. |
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
- **Peralihan sampai WS-80:** `desktop/support-matrix.json` saat ini hanya punya satu bidang `status`. Sampai WS-80 menerapkan dua bidang (kewajiban di papan), kolom Status gerbang Tabel A = nilai `status` JSON apa adanya (termasuk 9 `belum dikerjakan`), dan kolom Status kode = `—`. Saat WS-80 menerapkan dua bidang, `belum dikerjakan` pindah ke Status kode dan Status gerbang baris itu menjadi `menunggu-gerbang`.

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

## Tabel A: sel grid (96)

Kolom Sel = `os/role/feature/route`. Urutan identik dengan `desktop/support-matrix.json`; kolom Status gerbang = bidang `status` JSON (masa peralihan, lihat "Format kolom status"). Tabel ini dibangkitkan mekanis (lihat "Cara membangkitkan ulang"); jangan diedit dengan tangan.

| Sel | Status kode | Status gerbang | Bukti | Gerbang penutup |
|---|---|---|---|---|
| `macos/controller/capture/lan` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-LAN |
| `macos/controller/capture/tailscale` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-TS |
| `macos/controller/capture/ble` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-BLE |
| `macos/target/inject/lan` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-LAN |
| `macos/target/inject/tailscale` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-TS |
| `macos/target/inject/ble` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-BLE |
| `macos/both/clipboard_text/lan` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-LAN |
| `macos/both/clipboard_text/tailscale` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-TS |
| `macos/both/clipboard_text/ble` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-BLE |
| `macos/both/clipboard_files/lan` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-LAN |
| `macos/both/clipboard_files/tailscale` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-TS |
| `macos/both/clipboard_files/ble` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-BLE |
| `macos/both/file_transfer/lan` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-LAN |
| `macos/both/file_transfer/tailscale` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-TS |
| `macos/both/file_transfer/ble` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-BLE |
| `macos/controller/broadcast/lan` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-LAN |
| `macos/controller/broadcast/tailscale` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-TS |
| `macos/controller/broadcast/ble` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-BLE |
| `windows/controller/capture/lan` | — | `menunggu-gerbang` | — | GF-WIN + GF-LAN |
| `windows/controller/capture/tailscale` | — | `menunggu-gerbang` | — | GF-WIN + GF-TS |
| `windows/controller/capture/ble` | — | `menunggu-gerbang` | — | GF-WIN + GF-BLE |
| `windows/target/inject/lan` | — | `menunggu-gerbang` | — | GF-WIN + GF-LAN |
| `windows/target/inject/tailscale` | — | `menunggu-gerbang` | — | GF-WIN + GF-TS |
| `windows/target/inject/ble` | — | `menunggu-gerbang` | — | GF-WIN + GF-BLE |
| `windows/both/clipboard_text/lan` | — | `menunggu-gerbang` | — | GF-WIN + GF-LAN |
| `windows/both/clipboard_text/tailscale` | — | `menunggu-gerbang` | — | GF-WIN + GF-TS |
| `windows/both/clipboard_text/ble` | — | `menunggu-gerbang` | — | GF-WIN + GF-BLE |
| `windows/both/clipboard_files/lan` | — | `menunggu-gerbang` | — | GF-WIN + GF-LAN |
| `windows/both/clipboard_files/tailscale` | — | `menunggu-gerbang` | — | GF-WIN + GF-TS |
| `windows/both/clipboard_files/ble` | — | `menunggu-gerbang` | — | GF-WIN + GF-BLE |
| `windows/both/file_transfer/lan` | — | `menunggu-gerbang` | — | GF-WIN + GF-LAN |
| `windows/both/file_transfer/tailscale` | — | `menunggu-gerbang` | — | GF-WIN + GF-TS |
| `windows/both/file_transfer/ble` | — | `menunggu-gerbang` | — | GF-WIN + GF-BLE |
| `windows/controller/broadcast/lan` | — | `menunggu-gerbang` | — | GF-WIN + GF-LAN |
| `windows/controller/broadcast/tailscale` | — | `menunggu-gerbang` | — | GF-WIN + GF-TS |
| `windows/controller/broadcast/ble` | — | `menunggu-gerbang` | — | GF-WIN + GF-BLE |
| `linux/controller/capture/lan` | — | `menunggu-gerbang` | — | GF-X11 + GF-LAN |
| `linux/controller/capture/tailscale` | — | `menunggu-gerbang` | — | GF-X11 + GF-TS |
| `linux/controller/capture/ble` | — | `menunggu-gerbang` | — | GF-X11 + GF-BLE |
| `linux/target/inject/lan` | — | `menunggu-gerbang` | — | GF-X11 + GF-LAN |
| `linux/target/inject/tailscale` | — | `menunggu-gerbang` | — | GF-X11 + GF-TS |
| `linux/target/inject/ble` | — | `menunggu-gerbang` | — | GF-X11 + GF-BLE |
| `linux/both/clipboard_text/lan` | — | `menunggu-gerbang` | — | GF-X11 + GF-LAN |
| `linux/both/clipboard_text/tailscale` | — | `menunggu-gerbang` | — | GF-X11 + GF-TS |
| `linux/both/clipboard_text/ble` | — | `menunggu-gerbang` | — | GF-X11 + GF-BLE |
| `linux/both/clipboard_files/lan` | — | `menunggu-gerbang` | — | GF-X11 + GF-LAN |
| `linux/both/clipboard_files/tailscale` | — | `menunggu-gerbang` | — | GF-X11 + GF-TS |
| `linux/both/clipboard_files/ble` | — | `menunggu-gerbang` | — | GF-X11 + GF-BLE |
| `linux/both/file_transfer/lan` | — | `menunggu-gerbang` | — | GF-X11 + GF-LAN |
| `linux/both/file_transfer/tailscale` | — | `menunggu-gerbang` | — | GF-X11 + GF-TS |
| `linux/both/file_transfer/ble` | — | `menunggu-gerbang` | — | GF-X11 + GF-BLE |
| `linux/controller/broadcast/lan` | — | `menunggu-gerbang` | — | GF-X11 + GF-LAN |
| `linux/controller/broadcast/tailscale` | — | `menunggu-gerbang` | — | GF-X11 + GF-TS |
| `linux/controller/broadcast/ble` | — | `menunggu-gerbang` | — | GF-X11 + GF-BLE |
| `linux_wayland/controller/capture/lan` | — | `menunggu-gerbang` | — | GF-WL + GF-LAN |
| `linux_wayland/controller/capture/tailscale` | — | `menunggu-gerbang` | — | GF-WL + GF-TS |
| `linux_wayland/controller/capture/ble` | — | `menunggu-gerbang` | — | GF-WL + GF-BLE |
| `linux_wayland/target/inject/lan` | — | `menunggu-gerbang` | — | GF-WL + GF-LAN |
| `linux_wayland/target/inject/tailscale` | — | `menunggu-gerbang` | — | GF-WL + GF-TS |
| `linux_wayland/target/inject/ble` | — | `menunggu-gerbang` | — | GF-WL + GF-BLE |
| `linux_wayland/both/clipboard_text/lan` | — | `menunggu-gerbang` | — | GF-WL + GF-LAN |
| `linux_wayland/both/clipboard_text/tailscale` | — | `menunggu-gerbang` | — | GF-WL + GF-TS |
| `linux_wayland/both/clipboard_text/ble` | — | `menunggu-gerbang` | — | GF-WL + GF-BLE |
| `linux_wayland/both/clipboard_files/lan` | — | `menunggu-gerbang` | — | GF-WL + GF-LAN |
| `linux_wayland/both/clipboard_files/tailscale` | — | `menunggu-gerbang` | — | GF-WL + GF-TS |
| `linux_wayland/both/clipboard_files/ble` | — | `menunggu-gerbang` | — | GF-WL + GF-BLE |
| `linux_wayland/both/file_transfer/lan` | — | `menunggu-gerbang` | — | GF-WL + GF-LAN |
| `linux_wayland/both/file_transfer/tailscale` | — | `menunggu-gerbang` | — | GF-WL + GF-TS |
| `linux_wayland/both/file_transfer/ble` | — | `menunggu-gerbang` | — | GF-WL + GF-BLE |
| `linux_wayland/controller/broadcast/lan` | — | `menunggu-gerbang` | — | GF-WL + GF-LAN |
| `linux_wayland/controller/broadcast/tailscale` | — | `menunggu-gerbang` | — | GF-WL + GF-TS |
| `linux_wayland/controller/broadcast/ble` | — | `menunggu-gerbang` | — | GF-WL + GF-BLE |
| `macos/both/drag_native/lan` | — | `menunggu-gerbang` | — | GF-DRAG + GF-LAN |
| `macos/both/drag_native/tailscale` | — | `menunggu-gerbang` | — | GF-DRAG + GF-TS |
| `macos/both/drag_native/ble` | — | `menunggu-gerbang` | — | GF-DRAG + GF-BLE |
| `windows/both/drag_native/lan` | — | `belum dikerjakan` | — | GF-DRAG + GF-LAN |
| `windows/both/drag_native/tailscale` | — | `belum dikerjakan` | — | GF-DRAG + GF-TS |
| `windows/both/drag_native/ble` | — | `belum dikerjakan` | — | GF-DRAG + GF-BLE |
| `linux/both/drag_native/lan` | — | `belum dikerjakan` | — | GF-DRAG + GF-LAN |
| `linux/both/drag_native/tailscale` | — | `belum dikerjakan` | — | GF-DRAG + GF-TS |
| `linux/both/drag_native/ble` | — | `belum dikerjakan` | — | GF-DRAG + GF-BLE |
| `linux_wayland/both/drag_native/lan` | — | `belum dikerjakan` | — | — (tidak dapat ditutup: plan TIDAK termasuk butir 8) |
| `linux_wayland/both/drag_native/tailscale` | — | `belum dikerjakan` | — | — (tidak dapat ditutup: plan TIDAK termasuk butir 8) |
| `linux_wayland/both/drag_native/ble` | — | `belum dikerjakan` | — | — (tidak dapat ditutup: plan TIDAK termasuk butir 8) |
| `macos/both/drop_zone/lan` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-LAN |
| `macos/both/drop_zone/tailscale` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-TS |
| `macos/both/drop_zone/ble` | — | `menunggu-gerbang` | — | GF-MAC2 + GF-BLE |
| `windows/both/drop_zone/lan` | — | `menunggu-gerbang` | — | GF-WIN + GF-LAN |
| `windows/both/drop_zone/tailscale` | — | `menunggu-gerbang` | — | GF-WIN + GF-TS |
| `windows/both/drop_zone/ble` | — | `menunggu-gerbang` | — | GF-WIN + GF-BLE |
| `linux/both/drop_zone/lan` | — | `menunggu-gerbang` | — | GF-X11 + GF-LAN |
| `linux/both/drop_zone/tailscale` | — | `menunggu-gerbang` | — | GF-X11 + GF-TS |
| `linux/both/drop_zone/ble` | — | `menunggu-gerbang` | — | GF-X11 + GF-BLE |
| `linux_wayland/both/drop_zone/lan` | — | `menunggu-gerbang` | — | GF-WL + GF-LAN |
| `linux_wayland/both/drop_zone/tailscale` | — | `menunggu-gerbang` | — | GF-WL + GF-TS |
| `linux_wayland/both/drop_zone/ble` | — | `menunggu-gerbang` | — | GF-WL + GF-BLE |

## Tabel B: butir di luar grid

Status gerbang awal semua `menunggu-gerbang`. Status kode awal `—` (belum direkonsiliasi WS-80), kecuali semua `X-DRAG-*`: `belum dikerjakan`, karena belum ada kode drag native di arah mana pun: macOS hanya kerangka (`platform/macos/src/drag.rs:17`, "belum diimplementasikan"; WS-75/WS-76 belum jalan), Windows/Linux mengikuti Q-9(a) (kode ditulis di WS-70/71 hanya bila spike WS-75 "lanjut"). Catatan untuk WS-80: sel Tabel A `macos/both/drag_native/*` tertulis `menunggu-gerbang` karena mengikuti JSON milik WS-02, bukan karena ada kode; saat rekonsiliasi Status kodenya `belum dikerjakan`, sama dengan `X-DRAG-macos-macos`. Drag native Wayland di luar lingkup plan (TIDAK termasuk butir 8; memakai zona drop).

| ID | Butir | Status kode | Status gerbang | Bukti | Gerbang penutup |
|---|---|---|---|---|---|
| `X-MAC-MULTIMON` | multi-monitor dan Retina campuran macOS | — | `menunggu-gerbang` | — | GF-MAC2 |
| `X-SLEEPLOCK-macos` | sleep, lock, layar terkunci macOS: pelepasan input dan pulih | — | `menunggu-gerbang` | — | GF-MAC2 |
| `X-SLEEPLOCK-windows` | sleep, lock, layar terkunci Windows (termasuk Modern Standby): pelepasan input dan pulih | — | `menunggu-gerbang` | — | GF-WIN |
| `X-SLEEPLOCK-linux` | sleep, lock, layar terkunci Linux X11: pelepasan input dan pulih | — | `menunggu-gerbang` | — | GF-X11 |
| `X-SLEEPLOCK-linux_wayland` | sleep, lock, layar terkunci Linux Wayland: pelepasan input dan pulih | — | `menunggu-gerbang` | — | GF-WL |
| `X-WIN-DPI` | DPI campuran Windows | — | `menunggu-gerbang` | — | GF-WIN |
| `X-WIN-UIPI` | UIPI (jendela admin) Windows: penolakan terlapor, tanpa tuts tersangkut (input ke jendela admin sendiri tidak diklaim) | — | `menunggu-gerbang` | — | GF-WIN |
| `X-WIN-RECEIVER` | penerima file Windows (nama/path/ACL) | — | `menunggu-gerbang` | — | GF-WIN |
| `X-WL-GNOME` | Wayland GNOME kedua peran | — | `menunggu-gerbang` | — | GF-WL |
| `X-WL-KDE` | Wayland KDE kedua peran | — | `menunggu-gerbang` | — | GF-WL |
| `X-WL-CLIPCAPS` | pelaporan kemampuan clipboard compositor (dilaporkan tidak melebihi terbukti) | — | `menunggu-gerbang` | — | GF-WL |
| `X-LAN-MDNS` | mDNS di LAN nyata | — | `menunggu-gerbang` | — | GF-LAN |
| `X-LAN-MCAST-BLOCKED` | multicast diblokir, IP/hostname manual | — | `menunggu-gerbang` | — | GF-LAN |
| `X-LAN-CABLE` | cabut kabel / putus jaringan: pelepasan + pulih | — | `menunggu-gerbang` | — | GF-LAN |
| `X-MULTI-3` | 1 pengendali + ≥ 3 tujuan fisik: fokus A → B → C → D lewat tepi, clipboard dan file B → C lewat hub, Broadcast ke subset, satu tujuan lambat/putus | — | `menunggu-gerbang` | — | GF-LAN |
| `X-TS-MAGICDNS` | MagicDNS | — | `menunggu-gerbang` | — | GF-TS |
| `X-TS-IP` | IP tailnet | — | `menunggu-gerbang` | — | GF-TS |
| `X-TS-DIRECT` | jalur direct | — | `menunggu-gerbang` | — | GF-TS |
| `X-TS-RELAY` | jalur relay (DERP / peer-relay) | — | `menunggu-gerbang` | — | GF-TS |
| `X-TS-PORT-DENIED` | port ditolak (grants/firewall), diagnostik benar | — | `menunggu-gerbang` | — | GF-TS |
| `X-LEASE-SLOW-TS` | parameter lease rute lambat diukur di Tailscale relay | — | `menunggu-gerbang` | — | GF-TS |
| `X-BLE-NOIP` | Bluetooth tanpa IP: pairing, input, teks, file sampai batas | — | `menunggu-gerbang` | — | GF-BLE |
| `X-BLE-PLUS-IP` | BLE + IP bersamaan (pemilihan rute) | — | `menunggu-gerbang` | — | GF-BLE |
| `X-LEASE-SLOW-BLE` | parameter lease rute lambat diukur di BLE | — | `menunggu-gerbang` | — | GF-BLE |
| `X-PERF-P95-LAN` | p95 ≤ 20 ms LAN kabel | — | `menunggu-gerbang` | — | GF-PERF |
| `X-PERF-P95-1GIB` | p95 ≤ 40 ms saat transfer 1 GiB | — | `menunggu-gerbang` | — | GF-PERF |
| `X-PERF-RELEASE-CABLE` | pelepasan ≤ 2 s saat kabel dicabut atau paket dijatuhkan (dua arah dan satu arah) | — | `menunggu-gerbang` | — | GF-PERF |
| `X-PERF-SLOW-ROUTE` | latensi input di rute lambat saat pesan besar mengalir | — | `menunggu-gerbang` | — | GF-PERF |
| `X-PERF-WIFI-TS` | latensi input di Wi-Fi (satu AP) dan Tailscale direct: ambang p95 tertulis pemilik produk sebelum run, p95 + ε ≤ ambang pada kedua jalur, nol `seq` hilang/ganda, nol `expired` | — | `menunggu-gerbang` | — | GF-PERF (GF-PERF.6) |
| `X-KEY-LAYOUT` | karakter mengikuti layout tujuan, layout berbeda | — | `menunggu-gerbang` | — | GF-KEY |
| `X-KEY-IME` | IME | — | `menunggu-gerbang` | — | GF-KEY |
| `X-KEY-DEADKEY` | dead key | — | `menunggu-gerbang` | — | GF-KEY |
| `X-KEY-ALTGR` | AltGr | — | `menunggu-gerbang` | — | GF-KEY |
| `X-KEY-CTRLCMD` | tukar Ctrl/Cmd per tujuan | — | `menunggu-gerbang` | — | GF-KEY |
| `X-DRAG-macos-macos` | drag native macos → macos | `belum dikerjakan` | `menunggu-gerbang` | `platform/macos/src/drag.rs:17` kerangka | GF-DRAG |
| `X-DRAG-macos-windows` | drag native macos → windows | `belum dikerjakan` | `menunggu-gerbang` | — | GF-DRAG |
| `X-DRAG-macos-linux` | drag native macos → linux | `belum dikerjakan` | `menunggu-gerbang` | — | GF-DRAG |
| `X-DRAG-windows-macos` | drag native windows → macos | `belum dikerjakan` | `menunggu-gerbang` | — | GF-DRAG |
| `X-DRAG-windows-windows` | drag native windows → windows | `belum dikerjakan` | `menunggu-gerbang` | — | GF-DRAG |
| `X-DRAG-windows-linux` | drag native windows → linux | `belum dikerjakan` | `menunggu-gerbang` | — | GF-DRAG |
| `X-DRAG-linux-macos` | drag native linux → macos | `belum dikerjakan` | `menunggu-gerbang` | — | GF-DRAG |
| `X-DRAG-linux-windows` | drag native linux → windows | `belum dikerjakan` | `menunggu-gerbang` | — | GF-DRAG |
| `X-DRAG-linux-linux` | drag native linux → linux | `belum dikerjakan` | `menunggu-gerbang` | — | GF-DRAG |
| `X-DIST-WIN` | installer Windows bertanda tangan | — | `menunggu-gerbang` | — | GF-DIST |
| `X-DIST-MAC` | macOS Developer ID + notarization | — | `menunggu-gerbang` | — | GF-DIST |
| `X-DIST-LINUX` | paket Linux | — | `menunggu-gerbang` | — | GF-DIST |
| `X-DIST-UPGRADE` | upgrade mempertahankan pairing | — | `menunggu-gerbang` | — | GF-DIST |
| `X-DIST-NOHOOKS` | build distribusi tanpa kait uji (`dev-hooks`) | — | `menunggu-gerbang` | — | GF-DIST |

## Cara membangkitkan ulang

Dari akar repo; `jq` dipakai agar tidak ada salah ketik. Hasilnya adalah isi Tabel A (96 baris):

```sh
jq -r '.[] | "| `\(.os)/\(.role)/\(.feature)/\(.route)` | — | `\(.status)` | — | \(if .os=="linux_wayland" and .feature=="drag_native" then "— (tidak dapat ditutup: plan TIDAK termasuk butir 8)" else ((if .os=="macos" then "GF-MAC2" elif .os=="windows" then "GF-WIN" elif .os=="linux" then "GF-X11" else "GF-WL" end) as $f | (if .feature=="drag_native" then "GF-DRAG" else $f end) + " + " + (if .route=="lan" then "GF-LAN" elif .route=="tailscale" then "GF-TS" else "GF-BLE" end)) end) |"' desktop/support-matrix.json
```

Kolom Status kode dan Bukti dibangkitkan sebagai `—`. Setelah WS-80 menerapkan dua bidang di JSON, generator ini diganti WS-80 agar membaca kedua bidang; sampai itu, WS-80 dan penguji gerbang mengubah tabel ini dan `desktop/support-matrix.json` pada commit yang sama. Pemeriksaan kesamaan:

```sh
jq -r '.[].status' desktop/support-matrix.json | sort | uniq -c
grep -c '^| `[a-z_]*/[a-z]*/[a-z_]*/[a-z]*` |' docs/matriks-kemampuan.md   # 96
diff <(jq -r '<filter di atas>' desktop/support-matrix.json) <(grep '^| `[a-z_]*/[a-z]*/[a-z_]*/[a-z]*` |' docs/matriks-kemampuan.md)   # kosong
```
