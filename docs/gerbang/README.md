# Gerbang rilis fisik (DS-F)

Gerbang GF adalah pengujian lintas perangkat nyata yang tidak dapat ditutup dari satu Mac. Satu runbook per gerbang. Semua gerbang saat ini **belum dijalankan (tidak ada perangkat)**, dan tidak ada dukungan OS, peran, fitur, atau rute yang diklaim. Status sel ada di [../matriks-kemampuan.md](../matriks-kemampuan.md).

## Indeks

| Gerbang | Runbook | Cakupan | Perangkat minimum |
|---|---|---|---|
| GF-MAC2 | [GF-MAC2.md](GF-MAC2.md) | Mac ↔ Mac: kendali, tepi layar, gerak pointer rantai penuh, clipboard, file, Broadcast ke subset, sleep, lock, multi-monitor, Retina campuran | 2 Mac + 1 perangkat ketiga (OS apa pun) untuk Broadcast ke subset; layar kedua untuk multi-monitor |
| GF-WIN | [GF-WIN.md](GF-WIN.md) | Windows sebagai pengendali dan tujuan: capture, SendInput, DPI campuran, UIPI, clipboard teks dan file, penerima file | 1 PC Windows + 1 pendamping + 1 perangkat ketiga untuk Broadcast ke subset |
| GF-X11 | [GF-X11.md](GF-X11.md) | Linux X11 kedua peran, clipboard teks dan file | 1 PC Linux sesi X11 + 1 pendamping + 1 perangkat ketiga untuk Broadcast ke subset |
| GF-WL | [GF-WL.md](GF-WL.md) | Linux Wayland GNOME dan KDE, kedua peran, clipboard sesuai kemampuan compositor, terpisah | 1 PC Linux dengan kedua sesi + 1 pendamping + 1 perangkat ketiga untuk Broadcast ke subset |
| GF-LAN | [GF-LAN.md](GF-LAN.md) | mDNS pada LAN nyata, multicast aktif dan diblokir, cabut kabel; banyak tujuan `X-MULTI-3` (GF-LAN.9) | 2 perangkat pada satu segmen; 4 perangkat (1 pengendali + 3 tujuan) untuk GF-LAN.9 |
| GF-TS | [GF-TS.md](GF-TS.md) | Tailscale dua jaringan: MagicDNS, IP tailnet, langsung dan relay, port ditolak, parameter lease rute lambat (lihat juga [../../desktop/TAILSCALE.md](../../desktop/TAILSCALE.md)) | 2 perangkat pada tailnet |
| GF-BLE | [GF-BLE.md](GF-BLE.md) | Bluetooth tanpa IP: pairing, input, teks, file sampai batas; BLE + IP | 2 perangkat dengan adaptor BLE |
| GF-DRAG | [GF-DRAG.md](GF-DRAG.md) | Drag native per arah; arah yang wajib sebelum rilis mengikuti Q-10 | Pasangan OS terkait |
| GF-PERF | [GF-PERF.md](GF-PERF.md) | p95 ≤ 20 ms LAN kabel; ≤ 40 ms saat 1 GiB; pelepasan ≤ 2 detik saat kabel dicabut atau paket dijatuhkan (dua arah dan satu arah); latensi input pada rute lambat saat pesan besar mengalir; latensi Wi-Fi dan Tailscale direct (GF-PERF.6) | 2 perangkat, LAN kabel; Wi-Fi dan tailnet untuk GF-PERF.6 |
| GF-KEY | [GF-KEY.md](GF-KEY.md) | Keyboard lintas layout: karakter mengikuti layout tujuan; IME, dead key, AltGr; batas yang didukung dicatat | Pasangan OS dengan layout berbeda |
| GF-DIST | [GF-DIST.md](GF-DIST.md) | Installer Windows bertanda tangan, macOS Developer ID + notarization, paket Linux, upgrade mempertahankan pairing, build distribusi tanpa kait uji | Kredensial signing + mesin bersih |

Langkah pertama tiap runbook OS: bangun dan luncurkan aplikasi desktop di target, lalu pastikan adaptor native terpilih.

## Template runbook

Tiap `docs/gerbang/GF-XXX.md` memakai kerangka ini:

```
# GF-XXX: <judul>

Status gerbang: belum dijalankan (tidak ada perangkat). Jangan ubah status sel matriks dari bukti lokal.

## Tujuan
## Perangkat dan prasyarat        (perangkat minimum, OS/versi, jaringan, akun, langkah H bila ada, build yang dipakai)
## Langkah 0: bangun dan luncurkan  (bangun aplikasi desktop DI TARGET, luncurkan, pastikan adaptor native terpilih: cara memeriksanya)
## Langkah uji                    (bernomor GF-XXX.1, GF-XXX.2, …; tiap langkah: aksi, hasil yang diharapkan)
## Nilai yang dicatat             (tabel: nilai, satuan/format, langkah)
## Kriteria lulus                 (terukur; tes yang melewati dirinya ≠ lulus)
## Sel matriks yang ditutup       (pola sel grid + ID Tabel B; rujuk docs/matriks-kemampuan.md)
## Bila gagal                     (apa yang dicatat; butir gerbang `gagal`; Status gerbang sel tetap `menunggu-gerbang` dengan Bukti "GF gagal <tanggal>"; tidak ada klaim parsial)
## Lembar hasil                   (blok templat yang diisi penguji: tanggal, commit, OS+versi tiap perangkat, rute, hasil per langkah, bukti/log)
```

## Taksonomi status

Butir gerbang (di lembar hasil) hanya salah satu dari:

| Status | Arti |
|---|---|
| `lulus` | Ada bukti dari perintah atau skenario yang tercantum. |
| `gagal` | Kriteria tidak terpenuhi. |
| `terblokir-manusia (H-n)` | Langkah manusia H-n belum dilakukan. |
| `ditunda (Q-n)` | Pengguna memilih menunda. |
| `belum dikerjakan` | Belum ada kode atau belum dijalankan. |

Baris matriks punya dua kolom status (format lengkap di [../matriks-kemampuan.md](../matriks-kemampuan.md), "Format kolom status"): **Status kode** (`terverifikasi-lokal`, `aplikasi-terkompilasi`, `adaptor-terkompilasi`, `belum dikompilasi`, `belum dikerjakan`, atau `—` = belum direkonsiliasi; diisi WS-80) dan **Status gerbang** (`menunggu-gerbang` atau `lulus-gerbang <ID> <YYYY-MM-DD>`; diisi penguji gerbang). Tidak ada nilai lain (kecuali masa peralihan sampai WS-80, lihat matriks "Peralihan sampai WS-80").

## Aturan klaim

- Dukungan OS, peran, fitur, atau rute hanya diklaim setelah gerbangnya lulus.
- Bukti lokal (satu Mac, tes otomatis, cek kompilasi) tidak pernah menutup GF.
- Tes yang melewati dirinya (`skip`, tes tanpa perangkat) bukan `lulus`.
- Gagal berarti `gagal` untuk seluruh langkah terkait; tidak ada klaim parsial.
- Sel grid hanya tertutup bila gerbang fungsi (menurut OS; `drag_native` → GF-DRAG) dan gerbang rute (`lan` → GF-LAN, `tailscale` → GF-TS, `ble` → GF-BLE) sama-sama lulus. Aturan lengkap (termasuk Broadcast ke subset, Wayland dua compositor, dan agregasi `drag_native`) di [../matriks-kemampuan.md](../matriks-kemampuan.md), "Aturan" butir 3.
- **Batas tercatat TIDAK PERNAH menaikkan sel atau baris.** Batas yang ditemukan (compositor, OS, pengelola berkas, IME, UIPI) dicatat sebagai langkah `gagal` dengan catatan "batas: …" (bukan P1 bila tidak ada kerusakan keadaan) dan ditulis di kolom Bukti; baris tetap `menunggu-gerbang` (matriks, Aturan 4).
- Setiap langkah yang dirujuk tabel "Sel matriks yang ditutup" sebuah runbook punya baris kriteria terukur di "Kriteria lulus" runbook itu; sel naik hanya bila semua langkah itu `lulus`.

## Aturan ukur pelepasan (AP)

Dipakai semua runbook untuk kriteria "semua tuts/tombol milik sesi dilepas ≤ 2 detik" dan "pengendali kembali lokal ≤ 2 detik"; aturannya sama dengan GF-PERF.4.

1. **Titik acuan** = saat aksi pemicu: chord darurat, Ambil alih, `kill`, cabut kabel atau matikan Wi-Fi/Bluetooth, kunci layar, tidur, aturan DROP, membekukan proses. Bukan "pertukaran terakhir yang dapat memperbarui masa lease": titik itu tidak teramati pada build tanpa `dev-hooks`. Aksi selalu terjadi sesudah pertukaran terakhir, dan selisihnya paling banyak satu heartbeat.
2. **Cara mencatat pada build tanpa `dev-hooks`:** satu rekaman video (kamera yang merekam kedua layar, atau perekam layar di kedua sisi dengan jam yang sama terlihat di kedua rekaman; ≥ 30 fps, 60 fps disarankan) yang memuat aksi pemicu, penampil input mentah di tujuan, dan indikator mode di pengendali. Penampil input mentah: halaman HTML lokal yang mencetak `keydown`/`keyup`/`mousedown`/`mouseup` dengan cap waktu (berlaku di semua OS), atau `xev` (X11), `wev` (Wayland), Keyboard Viewer (macOS, tuts saja); nama alat dicatat.
3. **Waktu terukur** = selang dari bingkai aksi sampai bingkai pelepasan tampak (`keyup`/`mouseup` untuk SEMUA tuts dan tombol yang ditahan) atau, untuk "kembali lokal", sampai input lokal pengendali kembali mengenai aplikasi lokal.
4. **Lulus** bila waktu terukur + satu heartbeat ≤ 2 detik: + 200 ms di rute cepat (`lan`, Tailscale direct; `LEASE_FAST_DEFAULT`, `src/proto.rs:1099-1103`), + 400 ms di rute lambat (Tailscale relay, BLE; `LEASE_SLOW_DEFAULT`, `src/proto.rs:1105-1109`). Tiap percobaan dinilai sendiri (bukan rata-rata); angka mentah dan angka tambahan dicatat terpisah.
5. Log lease (`TETITUTS_LATENCY_LOG`, K-9) hanya ada di build `dev-hooks` dan hanya dipakai di GF-PERF, GF-TS.7, dan GF-BLE.9; runbook lain tidak membutuhkannya.

## Pasangan berarah (plan: "Kompatibilitas", sembilan pasangan berarah, semua backend Linux)

Diisi dari lembar hasil GF-MAC2, GF-WIN, GF-X11, dan GF-WL (pendamping P boleh ber-OS apa pun, termasuk OS yang sama, supaya semua pasangan terisi). Satu pasangan `lulus` bila langkah kendali dasar (capture di pengendali, injeksi di tujuan) runbook terkait `lulus` untuk arah itu. Kolom Linux diisi per backend: X11, Wayland GNOME, Wayland KDE. Isi tiap sel dengan status butir gerbang + tanggal + lembar hasil; awal semua `belum dikerjakan`.

| Pengendali → tujuan | Runbook | Status (Linux: X11 / GNOME / KDE) |
|---|---|---|
| macOS → macOS | GF-MAC2 | `belum dikerjakan` |
| macOS → Windows | GF-WIN (P = Mac) | `belum dikerjakan` |
| macOS → Linux | GF-X11, GF-WL (P = Mac) | `belum dikerjakan` / `belum dikerjakan` / `belum dikerjakan` |
| Windows → macOS | GF-WIN (P = Mac) | `belum dikerjakan` |
| Windows → Windows | GF-WIN (P = PC Windows kedua) | `belum dikerjakan` |
| Windows → Linux | GF-WIN (P = Linux) atau GF-X11/GF-WL (P = Windows) | `belum dikerjakan` / `belum dikerjakan` / `belum dikerjakan` |
| Linux → macOS | GF-X11, GF-WL (P = Mac) | `belum dikerjakan` / `belum dikerjakan` / `belum dikerjakan` |
| Linux → Windows | GF-X11, GF-WL (P = Windows) | `belum dikerjakan` / `belum dikerjakan` / `belum dikerjakan` |
| Linux → Linux | GF-X11, GF-WL (P = PC Linux kedua) | `belum dikerjakan` / `belum dikerjakan` / `belum dikerjakan` |

Baris "Kompatibilitas" plan terpenuhi hanya bila kesembilan baris `lulus` untuk semua backend Linux. Tabel ini catatan pelacakan; ia tidak menaikkan sel matriks sendiri.

## Mengisi lembar hasil dan memperbarui matriks

1. Jalankan runbook di perangkat nyata, isi **Lembar hasil** di berkas runbook: tanggal, commit, OS+versi tiap perangkat, rute, hasil per langkah, bukti/log.
2. Beri status butir gerbang dari taksonomi di atas. Tanpa bukti, jangan isi `lulus`.
3. Bila gerbang lulus, untuk tiap sel/baris yang ditutupnya (dan hanya bila semua gerbang penutupnya sudah lulus): kolom **Status gerbang** diganti `lulus-gerbang <ID> <YYYY-MM-DD>`, kolom **Status kode** tidak diubah, kolom **Bukti** ditambah jalur lembar hasil. Ubah `docs/matriks-kemampuan.md` **dan** `desktop/support-matrix.json` pada commit yang sama. Sampai WS-80 menerapkan dua bidang di JSON (kewajiban di papan), jangan menulis nilai `lulus-gerbang` ke bidang tunggal `status`; catat hasil di lembar hasil dan serahkan ke WS-80. UI membaca JSON untuk melabeli fitur yang belum terverifikasi.
4. Bila gagal, catat apa yang gagal di lembar hasil; Status gerbang tetap `menunggu-gerbang` dengan Bukti "GF-xx gagal <tanggal>, lembar hasil".
5. Isi tabel "Pasangan berarah" di atas dari lembar hasil runbook OS.
