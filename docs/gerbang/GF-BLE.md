# GF-BLE: Bluetooth tanpa IP, BLE + IP, dan pengukuran lease rute lambat

Status gerbang: belum dijalankan (tidak ada perangkat). Jangan ubah status sel matriks dari bukti lokal.

## Tujuan

Membuktikan pada dua perangkat dengan adaptor BLE nyata bahwa: pairing, input, teks, dan file sampai batas ukuran bekerja tanpa jalur IP (D-18: TLS yang sama di atas pipa GATT berkanal logis); bahwa pemilihan rute benar saat BLE dan IP tersedia bersamaan; dan mengukur apakah parameter lease rute lambat bertahan di BLE. Kriteria sumber: `BUILDING_PLAN.md` bagian 2 (baris "Hanya Bluetooth tersedia") dan bagian 8 (baris "Bluetooth"). Bukti lokal L-16(d) (TLS + kendali + kanal data di atas tautan BLE tiruan satu pipa) hanya membuktikan logika; tidak ada radio, adaptor, atau perangkat nyata di dalamnya.

## Perangkat dan prasyarat

- Minimal 2 perangkat dengan adaptor Bluetooth LE. Catat OS+versi, model adaptor, dan peran radio yang didukung (central, peripheral, atau keduanya); gerbang ini menutup sel `<os>/*/*/ble` hanya untuk OS yang ikut. Sel BLE per OS juga bergantung pada adaptor BLE OS itu (`platform/ble`, matriks Aturan 3b).
- Build desktop dengan fitur Cargo `ble` (bawaan mati) dan `experimental.ble` dinyalakan di pengaturan (`settings.json`) di kedua perangkat (WS-74, plan "Rencana rollout"). Tanpa keduanya pilihan Bluetooth tidak tampil dan butir ini tidak dapat dijalankan.
- Izin Bluetooth diberikan ke aplikasi (H-2; macOS: bundel `local.tetituts.desktop`; Windows/Linux: izin/BlueZ sesuai OS, dicatat).
- Kemampuan mematikan jalur IP di kedua sisi (Wi-Fi/Ethernet/Tailscale dimatikan atau mode pesawat dengan Bluetooth tetap hidup) untuk GF-BLE.2-.6; satu jalur IP yang bisa dinyalakan kembali untuk GF-BLE.7.
- Jarak, gangguan radio, dan mouse Bluetooth fisik (untuk GF-BLE.8) tercatat. Jarak awal: kedua perangkat berdekatan (di bawah 1 m); jarak dan hambatan dicatat bila diubah.
- Pairing kode 6 digit (jendela 60 detik lewat aksi eksplisit).
- Build ukur (GF-BLE.9): fitur `dev-hooks` (K-9) hanya untuk pengukuran; cap waktu `TETITUTS_LATENCY_LOG` monotonik per host dan tidak dapat dibandingkan lintas host.

## Langkah 0: bangun dan luncurkan

1. Di TIAP perangkat, bangun aplikasi desktop di perangkat itu dengan fitur `ble`: `cargo build --locked --manifest-path desktop/Cargo.toml --features ble` (rincian per OS: Langkah 0 runbook OS-nya, yaitu [GF-MAC2](GF-MAC2.md), [GF-WIN](GF-WIN.md), [GF-X11](GF-X11.md), [GF-WL](GF-WL.md); tambahkan `--features ble`).
2. Luncurkan; nyalakan `experimental.ble`; berikan izin Bluetooth (H-2). Pilihan Bluetooth tampil di panel koneksi berlabel eksperimental (WS-74 sub-tugas 6).
3. Pastikan adaptor native terpilih: menunggu WS-74 (`runtime.rs` mengisi `Adapters.ble` dari `platform/ble` bila fitur `ble` aktif) dan WS-40; belum ada diagnostik adaptor yang ditetapkan plan, jadi nama flag tidak dikarang. Catat apa yang tampil (status adaptor dan izin dari aplikasi, label `AppState.support`, peran radio yang dilaporkan). Bila adaptor terpilih tidak dapat dibuktikan (mis. hanya tautan tiruan yang tersedia), tulis "tidak dapat dibuktikan"; gerbang tidak lulus.

## Langkah uji

- **GF-BLE.1 deteksi kemampuan dan penemuan.** Jalankan penemuan Bluetooth di kedua perangkat. Harapan: peran radio tiap perangkat terdeteksi dan tampil sebelum pairing; perangkat lain muncul sebagai kandidat bersumber `ble`; fitur yang tidak didukung pasangan adaptor ditampilkan keterbatasannya (bukan gagal diam-diam). Alamat BLE berbentuk `ble://<id>` (`src/routes.rs:70`, pengenal ≤ 64 byte).
- **GF-BLE.2 pairing tanpa IP.** Matikan jalur IP di kedua sisi. Pasangkan lewat Bluetooth (kode 6 digit cocok di kedua layar). Harapan: sukses; pairing di kanal 0; peer tersimpan dengan alamat `ble://<id>`.
- **GF-BLE.3 input.** Pindahkan fokus ke tujuan. Ketik dan gerakkan mouse di area uji tujuan; tahan tuts lalu lepas fokus. Harapan: input diterima benar tanpa tuts/klik ganda atau hilang; tuts tertahan dilepas saat lease berakhir. Ulangi dengan peran berlawanan (pengendali sebagai peripheral dan sebagai central) bila adaptor mendukung kedua peran; catat pasangan peran yang lulus.
- **GF-BLE.4 teks.** Salin teks pendek dan teks sekitar 1 MiB (batas `max_clip_text_bytes`, `src/proto.rs:1081`) di satu sisi; tempel di sisi lain. Harapan: sampai utuh (hash/panjang sama). Catat durasi.
- **GF-BLE.5 file sampai batas.** Kirim berkas kecil, lalu berkas mendekati batas rute lambat 5 MiB (`max_file_bytes_slow`, `src/proto.rs:1077`), lalu berkas sedikit di atas batas. Harapan: yang ≤ batas sampai dengan SHA-256 sumber = tujuan; yang di atas batas ditolak dengan pesan yang jelas; karena jalur IP sengaja dimatikan di langkah ini, pesan menyebut batas ukuran rute Bluetooth dan tidak menawarkan jalur yang tidak ada. Tawaran pindah ke jalur IP (D-18) diuji di GF-BLE.7 saat IP hidup: kirim berkas di atas batas ketika rute aktif `ble` dan IP tersedia, harapan aplikasi menawarkan jalur IP. Catat laju (KiB/s) dan jumlah koneksi data yang berhasil.
- **GF-BLE.6 koneksi serentak.** Selama berkas mengalir di kanal data, minta lease dan gerakkan input; kirim teks. Harapan: input tidak kelaparan, tidak ada `expired` (kanal 0 didahulukan, D-18).
- **GF-BLE.7 BLE + IP bersamaan.** Nyalakan jalur IP dan Bluetooth di kedua sisi untuk peer yang sudah dipasangkan. Harapan: urutan coba LAN, manual, Tailscale, lalu Bluetooth (D-14): koneksi memakai IP dan kelas rute cepat. Matikan IP saat sesi aktif, lalu mulai ulang pemilihan: aplikasi boleh tersambung kembali lewat BLE setelah memeriksa ulang identitas; pengguna memilih ulang tujuan untuk memulai kendali (`BUILDING_PLAN.md` bagian 2). Nyalakan IP lagi: rute kembali ke IP. Catat rute aktif di tiap tahap. Tidak boleh ada dua entri untuk satu perangkat (disatukan per fingerprint).
- **GF-BLE.8 mouse Bluetooth fisik dan gangguan.** Ulangi GF-BLE.3 dengan mouse Bluetooth fisik aktif di pengendali, lalu dengan gangguan radio (mis. banyak perangkat 2,4 GHz di dekatnya atau jarak lebih jauh; catat kondisi). Harapan: input tetap benar; bila terputus, tuts dilepas saat lease habis dan peer pulih tanpa pairing ulang.
- **GF-BLE.9 pengukuran lease rute lambat (BLE).** Nilai bawaan yang diuji: masa lease 1500 ms, heartbeat 400 ms, tenggat grant 1500 ms (`LEASE_SLOW_DEFAULT`, `src/proto.rs:1105-1109`; rute BLE selalu kelas lambat, `src/routes.rs:397-401`; parameter lewat `routes::params`, `src/routes.rs:426-433`); potongan `Part` 2 KiB (`src/proto.rs:38`); tenggat I/O data 120 s (`src/routes.rs:50`). Buffer kirim 8 KiB (`src/link.rs:221`) berlaku untuk soket TCP; BLE tanpa `SO_SNDBUF` (papan, ERATA R-3), jadi anggaran in-flight BLE memakai batas satu record pada kanal 0 (D-04/D-18). Kondisi jaminan lease: RTT < separuh masa lease, yaitu < 750 ms. Ukur:
  1. RTT aplikasi atau BLE: catat sebagai distribusi (min/median/p95/maks) dari log `Ping`/`Pong` (build `dev-hooks`) atau cara lain yang dicatat penguji; tulis cara yang dipakai.
  2. Pertahankan lease aktif sekurangnya 30 menit (usulan runbook; ubah bila pemilik produk menetapkan lain): hitung `expired`/`ended` (log `TETITUTS_LATENCY_LOG`, K-9).
  3. Selama itu kirim ClipData ~1 MiB dan berkas ~5 MiB; catat `expired` dan laju.
  4. Waktu dari permintaan lease sampai `Grant` terhadap tenggat grant 1500 ms.
  5. Matikan Bluetooth di salah satu sisi atau bekukan proses tujuan tanpa pemutusan bersih: waktu pengendali kembali ke mode lokal dan pelepasan tuts di tujuan, diukur menurut AP ([README.md](README.md), "Aturan ukur pelepasan"; acuan = saat Bluetooth dimatikan atau proses dibekukan; rute lambat: lulus bila waktu terukur + 400 ms ≤ 2 detik).
  Nilai yang melanggar batas dicatat apa adanya dan butir dinyatakan gagal; mengubah parameter (batas atas masa lease 1500 ms, D-05) adalah keputusan desain di luar gerbang ini.
- **GF-BLE.10 ulang fitur per OS peserta.** Untuk setiap OS yang ikut, ulangi pada rute `ble` subset fitur minimum: `controller/capture`, `target/inject`, `both/clipboard_text`, `both/file_transfer` (sampai batas 5 MiB), `both/drop_zone`, `both/clipboard_files` (hanya bila ukuran isi di bawah batas rute lambat). `controller/broadcast` hanya bila diulang dengan bukti subset (≥ 3 perangkat, matriks Aturan 3c) dan `both/drag_native` hanya bila blok GF-DRAG diulang di rute ini (lembar terpisah); `drag_native` tetap membutuhkan GF-DRAG.

## Nilai yang dicatat

| Nilai | Satuan/format | Langkah |
|---|---|---|
| OS+versi, model adaptor, peran radio yang didukung | teks | 0, GF-BLE.1 |
| Pasangan peran (central/peripheral) yang lulus | teks | GF-BLE.3 |
| Hasil pairing, input, teks (1 MiB) | lulus/gagal + durasi | GF-BLE.2-.4 |
| Hasil berkas ≤ 5 MiB (hash cocok) dan di atas batas (pesan batas) | ya/tidak + teks | GF-BLE.5 |
| Tawaran jalur IP untuk berkas di atas batas saat IP hidup | ya/tidak | GF-BLE.7 |
| Laju transfer, jumlah koneksi data yang lulus | KiB/s, bilangan | GF-BLE.5 |
| Rute aktif tiap tahap BLE + IP | lan/ble/... | GF-BLE.7 |
| Kondisi gangguan radio, jarak | teks | GF-BLE.8 |
| RTT: min/median/p95/maks dan cara ukur | ms + teks | GF-BLE.9.1 |
| `expired`/`ended` selama pengukuran; durasi | bilangan, menit | GF-BLE.9.2-.3 |
| Waktu request sampai Grant | ms | GF-BLE.9.4 |
| Waktu kembali lokal; pelepasan tuts | ms | GF-BLE.9.5 |
| Hasil per fitur per OS pada rute ble | lulus/gagal | GF-BLE.10 |

## Kriteria lulus

1. GF-BLE.1: peran radio tiap perangkat tampil sebelum pairing; perangkat lain muncul sebagai kandidat bersumber `ble` dalam 60 detik pada 3 dari 3 percobaan; pasangan peran yang tidak didukung adaptor menampilkan keterbatasan (0 kegagalan diam-diam).
2. GF-BLE.2-.5: pairing, input (0 tuts hilang/ganda dari 200 karakter), teks 1 MiB (hash/panjang sama), dan berkas sampai batas 5 MiB (SHA-256 sumber = tujuan) berhasil tanpa jalur IP aktif (terbukti: IP dimatikan di kedua sisi dan rute aktif tercatat `ble`); berkas di atas batas ditolak dengan pesan batas ukuran yang jelas (tanpa menawarkan jalur yang tidak ada).
3. GF-BLE.6: nol `expired` selama transfer; input tidak kelaparan (0 tuts hilang/ganda dari 200 karakter yang diketik selama transfer).
4. GF-BLE.7: pemilihan rute sesuai urutan D-14; satu entri per perangkat; berkas di atas batas saat rute aktif `ble` dan IP tersedia memunculkan tawaran jalur IP.
5. GF-BLE.8: dengan mouse Bluetooth fisik aktif dan dengan gangguan radio, 0 tuts hilang/ganda dari 200 karakter; bila tautan putus, pelepasan menurut AP (+ 400 ms ≤ 2 detik) dan peer pulih tanpa pairing ulang.
6. GF-BLE.9: nol `expired` selama pengukuran pada RTT p95 < 750 ms termasuk saat ClipData ~1 MiB dan berkas ~5 MiB; request → `Grant` ≤ 1500 ms; kembali lokal dan pelepasan dengan waktu terukur + 400 ms ≤ 2 detik (AP); nilai terukur dicatat sebagai angka akhir rute lambat BLE. Target latensi input saat transfer BLE: ambang p95 belum ditetapkan di plan ("target input tetap memenuhi ambang yang ditetapkan", `BUILDING_PLAN.md` bagian 8); pemilik produk menetapkannya sebelum run dan menulisnya di lembar hasil. Tanpa ambang tertulis butir ini tidak dapat dinyatakan lulus. RTT p95 ≥ 750 ms: X-LEASE-SLOW-BLE tidak dinilai pada run itu (GF-BLE.9 `belum dikerjakan` dengan catatan kondisi RTT; ulangi dengan jarak/gangguan lebih kecil), bukan lulus.
7. GF-BLE.10: untuk tiap fitur × OS yang diulang, kriteria terukur langkah runbook OS yang sama terpenuhi (mis. 0 tuts hilang/ganda dari 200 karakter, hash sumber = tujuan), dengan berkas ≤ 5 MiB dan pelepasan menurut AP + 400 ms. Sel `<os>/<role>/<feature>/ble` naik hanya untuk fitur × OS yang `lulus` di sini dan di gerbang fungsi OS-nya.

## Sel matriks yang ditutup

Sel grid (matriks, Aturan 3): `macos/*/*/ble`, `windows/*/*/ble`, `linux/*/*/ble`, `linux_wayland/*/*/ble`, masing-masing hanya untuk OS yang ikut dan fitur yang diulang (GF-BLE.10) dan lulus; syarat kedua: gerbang fungsi OS terkait lulus, dan adaptor BLE OS itu terbukti (Langkah 0). Butir Tabel B: X-BLE-NOIP (GF-BLE.2-.6), X-BLE-PLUS-IP (GF-BLE.7), X-LEASE-SLOW-BLE (GF-BLE.9). Rujuk `docs/matriks-kemampuan.md`.

## Bila gagal

Catat langkah, peran radio, kondisi radio, log, dan versi OS/adaptor; butir `gagal` tanpa klaim parsial; Status gerbang sel `…/ble` terkait tetap `menunggu-gerbang` (peran radio yang tidak didukung dicatat sebagai keterbatasan, bukan dihapus dari sel). Bila izin atau adaptor tidak tersedia: `terblokir-manusia (H-2)`. Bila X-LEASE-SLOW-BLE gagal, laporkan angka terukur ke pemilik keputusan D-05; jangan mengubah parameter di runbook ini.

## Lembar hasil

```
Tanggal:                Commit:               Penguji:
Perangkat 1: OS+versi:      adaptor:      peran radio:
Perangkat 2: OS+versi:      adaptor:      peran radio:
Build (fitur ble? dev-hooks untuk ukur?):   experimental.ble dinyalakan?   Izin H-2:
Adaptor terpilih (bukti atau "tidak dapat dibuktikan"):
GF-BLE.1 :       GF-BLE.2 (IP mati terbukti?) :       GF-BLE.3 (pasangan peran) :
GF-BLE.4 : durasi=      GF-BLE.5 : <=5 MiB hash=  laju=  KiB/s   >batas: pesan=
GF-BLE.6 :       GF-BLE.7 : rute tahap1=  tahap2=  tahap3=      GF-BLE.8 : kondisi=  hasil=
GF-BLE.9 : RTT min/med/p95/maks=   cara=     durasi=  menit  expired=    request->Grant=  ms
           ClipData ~1 MiB: expired=    berkas ~5 MiB: expired=    kembali lokal=  ms
           Ambang p95 input saat transfer (ditetapkan pemilik sebelum run):      hasil:
GF-BLE.7 : berkas > batas saat IP hidup: tawaran IP muncul?
GF-BLE.10 : fitur x OS -> lulus | gagal | belum dikerjakan (tidak diulang)
Butir Tabel B: X-BLE-NOIP=   X-BLE-PLUS-IP=   X-LEASE-SLOW-BLE=
```
