# GF-PERF: latensi input, pelepasan saat kabel dicabut, dan rute lambat

Status gerbang: belum dijalankan (tidak ada perangkat). Jangan ubah status sel matriks dari bukti lokal.

## Tujuan

Mengukur pada dua perangkat nyata di LAN kabel: (1) p95 latensi input ≤ 20 ms tanpa beban; (2) p95 ≤ 40 ms saat file 1 GiB mengalir; (3) semua tuts/tombol milik sesi dilepas ≤ 2 detik saat kabel dicabut; (4) perilaku latensi input di rute lambat saat pesan besar mengalir; (5) latensi input di Wi-Fi dan Tailscale direct (GF-PERF.6). Target adalah target awal dari `BUILDING_PLAN.md` bagian 8 (baris "Respons input" dan "Putus sambungan"). Bukti lokal L-14 (loopback, satu jam monotonik host: p95 ≤ 5 ms tanpa beban, ≤ 10 ms saat 1 GiB) dan L-07 bukan pengganti: tidak ada jaringan, adaptor OS tujuan, atau jam terpisah di dalamnya.

## Perangkat dan prasyarat

- 2 perangkat berkabel Ethernet (gigabit), langsung atau lewat satu switch, tanpa Wi-Fi aktif, tanpa VPN/Tailscale pada jalur uji LAN (berlaku untuk GF-PERF.1-.4; GF-PERF.6 sengaja memakai Wi-Fi dan Tailscale direct). Satu pengendali dan satu tujuan; catat OS+versi dan model NIC. OS tidak menaikkan sel grid (lihat "Sel matriks yang ditutup"), tetapi hasil dicatat per pasangan OS.
- Untuk GF-PERF.5: jalur rute lambat dari GF-TS (Tailscale relay terbukti) dan/atau GF-BLE (BLE tanpa IP). Prasyarat tiap rute mengikuti runbook itu.
- Untuk GF-PERF.6: satu AP Wi-Fi (kedua perangkat lewat Wi-Fi, Ethernet dicabut; standar Wi-Fi, pita, dan kekuatan sinyal dicatat) dan tailnet dengan jalur direct terbukti (`tailscale ping` melaporkan direct; prasyarat GF-TS).
- Build ukur: fitur `dev-hooks` (K-9) diperlukan untuk sumber berskrip (`TETITUTS_SOURCE=script`, `TETITUTS_SCRIPT_PATH`), `TETITUTS_LATENCY_LOG`, dan perekam (`TETITUTS_SINK=record`, `TETITUTS_RECORD_PATH`). Build ini bukan build distribusi (GF-DIST); biaya pencatatan ikut terukur dan dicatat. Sumber berskrip mengirim input sintetis ke tujuan: jalankan di area uji tanpa dokumen penting, dan pakai sink `native` (bukan `record`) untuk GF-PERF.2-.3, karena target mengukur sampai adaptor tujuan menyerahkan ke OS; hasil dengan sink `record` dicatat terpisah dan tidak dihitung lulus.
- Pairing selesai (kode 6 digit). Berkas uji 1 GiB (acak) dan SHA-256 sumbernya.
- Akses firewall/jaringan untuk menjatuhkan paket diam-diam (GF-PERF.4b): `pfctl`/`iptables`/`New-NetFirewallRule` dengan hak admin di tujuan. Tanpa itu variasi b `terblokir-manusia`.
- Sumber waktu: lihat "Sumber waktu dan lintas host" di bawah; perlu NTP/PTP atau alat yang setara pada kedua host.

## Sumber waktu dan lintas host (baca sebelum mengukur)

Jam dua host berbeda. K-9 (plan) mendefinisikan cap waktu `TETITUTS_LATENCY_LOG` sebagai jam monotonik sistem **per host**: nilainya tidak dapat dikurangkan lintas host, dan satu jam tunggal hanya ada pada pengukuran di satu host (L-14). Konsekuensinya:

- **Pengukuran satu host (sah apa adanya).** Selisih dua cap pada host yang sama: pelepasan tuts di tujuan (GF-PERF.4), kembali ke mode lokal di pengendali, dan peristiwa lease (`granted`, `expired`, `ended`).
- **Latensi input lintas host (GF-PERF.2, .3, .5): metode A, diwajibkan untuk lulus.** Pengendali dan tujuan disinkronkan ke satu sumber (PTP, atau NTP dengan satu host/server LAN sebagai acuan bagi yang lain). Galat sinkronisasi ε diukur sebelum dan sesudah tiap sesi (mis. `chronyc tracking`/`sntp -d`/`w32tm /stripchart`, offset dan jitter), dicatat, dan hasil dilaporkan sebagai p95 beserta ε; lulus hanya bila p95 + ε ≤ ambang. Syarat tambahan yang BELUM ada di kode: cap pada log harus berasal dari jam dinding yang disinkronkan, bukan monotonik. Status: menunggu WS-30/WS-40 (pemilik kait engine) menambah cap jam dinding atau titik pencatatan lintas host; sampai ada, GF-PERF.2, .3, dan .5 tidak dapat dinyatakan lulus. Nama kait/flag tidak dikarang di sini.
- **Metode B, perkiraan pembanding (tidak cukup untuk lulus).** Dekomposisi: waktu lokal pengendali (diterima router sampai frame ditulis ke soket) + satu arah jaringan + waktu lokal tujuan (frame diterima sampai dispatch selesai), dengan satu arah jaringan paling banyak satu RTT aplikasi (`Ping`/`Pong`) per kejadian (batas atas tanpa asumsi simetri; RTT/2 hanya perkiraan bila jalur simetris). Titik pencatatan "frame ditulis ke soket" dan "frame diterima" belum dijanjikan plan; status: menunggu WS-30. Hasil metode B dicatat sebagai pembanding, tidak sebagai bukti lulus.
- Tidak boleh: mengurangkan cap monotonik dua host, atau menyebut latensi "dari RTT/2" sebagai p95 tanpa label metode dan galatnya.

## Langkah 0: bangun dan luncurkan

1. Di TIAP perangkat bangun aplikasi desktop di perangkat itu dengan fitur `dev-hooks`: `cargo build --locked --manifest-path desktop/Cargo.toml --features dev-hooks` (rincian per OS: Langkah 0 runbook OS-nya, yaitu [GF-MAC2](GF-MAC2.md), [GF-WIN](GF-WIN.md), [GF-X11](GF-X11.md), [GF-WL](GF-WL.md); tambahkan `--features dev-hooks`; macOS: bundel lewat `desktop/packaging/install-dev.sh`).
2. Luncurkan dengan port bawaan (`24832`, `desktop/src/profile.rs:16`) dan variabel kait yang dibutuhkan (`TETITUTS_SINK=native`, `TETITUTS_SOURCE=script` di pengendali, `TETITUTS_LATENCY_LOG=<berkas>`). Cara memberi variabel per OS: macOS lewat `desktop/packaging/run-profile.sh <profil> <port> TETITUTS_SINK=native ...` (bundel diluncurkan LaunchServices); Windows (PowerShell, jendela yang sama): `$env:TETITUTS_SINK='native'; $env:TETITUTS_LATENCY_LOG='C:\gf\lat.log'; desktop\target\debug\tetituts-desktop.exe`; Linux: `TETITUTS_SINK=native TETITUTS_LATENCY_LOG=/tmp/gf-lat.log desktop/target/debug/tetituts-desktop`. Periksa `dev-hooks-active.json` di direktori profil (pid + kait aktif, K-9) di tiap perangkat.
3. Pastikan adaptor native terpilih: menunggu WS-40; belum ada diagnostik adaptor di plan, jadi nama flag tidak dikarang. Catat apa yang tampil dan hasil gerbang fungsi OS terkait. Bila sink yang aktif ternyata perekam atau adaptor tidak dapat dibuktikan native, tulis "tidak dapat dibuktikan"; GF-PERF.2-.3 tidak lulus.
4. Catat: OS+versi, NIC, kecepatan tautan (`1000Mb/s full-duplex`), tanpa Wi-Fi aktif, sinkronisasi jam (offset awal ε).

## Langkah uji

- **GF-PERF.1 dasar jaringan.** `ping`/RTT aplikasi 100 sampel tanpa beban; catat min/median/p95/maks. Ukur throughput mentah TCP bila alat ada (mis. `iperf3`) sebagai acuan transfer.
- **GF-PERF.2 p95 tanpa beban.** Fokus pada tujuan. Sumber berskrip mengirim sekurangnya 10.000 event tekan/lepas (jumlah sama dengan L-14) campur gerak mouse. Hitung p95 latensi per kejadian (metode A), catat ε. Periksa `seq` hilang atau ganda (harus nol). Target ≤ 20 ms.
- **GF-PERF.3 p95 saat 1 GiB.** Mulai pengiriman berkas 1 GiB lewat LAN (jalur `both/file_transfer`) dan, selama transfer berjalan, ulangi aliran event GF-PERF.2. Target p95 ≤ 40 ms. Setelah selesai: SHA-256 sumber = tujuan; catat durasi dan laju transfer; periksa nol `seq` hilang atau ganda dan nol `expired`.
- **GF-PERF.4 pelepasan saat kabel dicabut.** Satu host sebagai pengukur waktu per percobaan (jam tunggal): rujukan awal = waktu tautan turun yang tercatat OS di host yang kabelnya dicabut (`log stream --predicate 'subsystem == "com.apple.network"'`/`journalctl -k`/Peristiwa Windows, tulis perintah yang dipakai), lalu waktu pelepasan di host yang sama. Tahan Ctrl dan satu tombol mouse di fokus tujuan:
  a. cabut kabel TUJUAN: ukur di tujuan, dari tautan turun sampai semua tuts/tombol milik sesi dilepas (peristiwa pelepasan pada log lease/perekam; K-9);
  b. jatuhkan paket diam-diam di tujuan tanpa menutup TCP (aturan firewall DROP masuk dan keluar), rujukan awal = waktu aturan diterapkan di tujuan, ukur sampai pelepasan;
  b1. penghentian paket SATU arah (plan asal bagian 8): DROP hanya paket MASUK ke tujuan dari pengendali (tujuan masih dapat mengirim), lalu terpisah DROP hanya paket KELUAR dari tujuan ke pengendali; rujukan awal = waktu aturan diterapkan; ukur pelepasan di tujuan DAN kembali lokal di pengendali (masing-masing di host-nya sendiri);
  c. cabut kabel PENGENDALI: ukur di pengendali, dari tautan turun sampai kembali ke mode lokal (log capture/fokus, K-9; ≤ 2 detik, tenggat lease lokal pengendali, D-05 butir 1);
  Catatan sink: pelepasan terlihat di log hanya lewat perekam (`TETITUTS_SINK=record`, event lepas tercatat dengan `seq` dan cap waktu); lakukan varian a-b dengan sink record dan ulangi sekali dengan sink native sambil memeriksa visual (tuts/tombol tidak tertahan di OS), dan catat sink tiap percobaan.
  d. pada tiap a-c (termasuk b1), setelah kabel dipasang atau aturan dicabut: input lama tidak boleh dieksekusi (nol klik/ketikan sesudah lease mati) dan peer kembali online tanpa pairing ulang.
  Ulangi tiap variasi minimal 10 kali (usulan runbook; ubah bila pemilik produk menetapkan lain). Catatan batas bukti: rujukan awal adalah saat tautan turun, bukan "pertukaran terakhir yang dapat memperbarui masa kendali" (BUILDING_PLAN.md bagian 8); selisihnya paling banyak satu heartbeat (200 ms, `LEASE_FAST_DEFAULT`, `src/proto.rs:1099-1103`) di rute cepat. Karena itu lulus bila nilai terukur + 200 ms ≤ 2 detik; angka mentah dan angka tambahan dicatat terpisah. Aturan ini sama dengan AP ([README.md](README.md), "Aturan ukur pelepasan") yang dipakai semua runbook lain; bedanya hanya di sini waktu diambil dari log (build `dev-hooks`), di runbook lain dari rekaman.
- **GF-PERF.5 rute lambat saat pesan besar mengalir.** Jalankan pada Tailscale relay (GF-TS, jalur relay terbukti) dan pada BLE (GF-BLE), masing-masing terpisah. Parameter rute lambat: lease 1500 ms, heartbeat 400 ms, tenggat grant 1500 ms (`src/proto.rs:1105-1109`); `Part` 2 KiB (`src/proto.rs:38`); buffer kirim TCP kendali 8 KiB (`src/link.rs:221`, dipasang lewat `MuxConfig::for_route`, `src/link.rs:260-278`); batas berkas 5 MiB (`src/proto.rs:1077`). Ketentuan: (a) aliran event input GF-PERF.2 (metode A) saat ClipData ~1 MiB dikirim berulang; (b) saat berkas ~5 MiB (dan TransferOffer ≤ 2 MiB bila fitur menyajikannya) dikirim; (c) tanpa beban sebagai pembanding. Catat: p95/maks latensi input per kondisi, jumlah `expired`, laju efektif ClipData/berkas (KiB/s). Rujukan hitungan (papan, ERATA R-3): buffer kirim 8 KiB memberi muatan efektif sekitar 4-6 KiB per RTT di Linux dan pada RTT 250-300 ms ClipData/TransferOffer lewat relay bisa turun hingga ≤ 20 KiB/s. Angka terukur menjadi angka akhir yang ditetapkan GF-PERF; bila laju tidak dapat diterima, catat sebagai masukan keputusan (mis. `TCP_NOTSENT_LOWAT`, D-04), bukan diubah di runbook ini.
  Ambang latensi input untuk rute lambat belum ditetapkan di plan (plan hanya menyatakan "batas latensi nyata pada rute lambat baru terbukti di GF-PERF"). Pemilik produk menetapkan dan menulis ambangnya di lembar hasil sebelum run; tanpa ambang tertulis X-PERF-SLOW-ROUTE tidak dapat dinyatakan lulus. Syarat tanpa ambang yang berlaku tetap: nol `expired` selama pesan besar mengalir, dan input tetap sampai tanpa hilang atau ganda.
- **GF-PERF.6 Wi-Fi dan Tailscale direct.** Ulangi GF-PERF.2 (tanpa beban) dan GF-PERF.3 (saat berkas mengalir; di Wi-Fi 1 GiB, di Tailscale direct 1 GiB) dengan metode A dan ε tercatat, pada dua jalur terpisah: (a) kedua perangkat lewat Wi-Fi pada satu AP; (b) Tailscale direct antara dua jaringan fisik (jalur direct dibuktikan `tailscale ping` sebelum dan sesudah). Catat RTT (GF-PERF.1) di tiap jalur. Plan menetapkan ambang hanya untuk LAN kabel; pemilik produk menetapkan dan menulis ambang p95 Wi-Fi dan Tailscale direct di lembar hasil sebelum run. Tanpa ambang tertulis, GF-PERF.6 hanya mencatat angka dan tidak dapat dinyatakan lulus. Syarat yang berlaku tanpa ambang: nol `seq` hilang/ganda dan nol `expired`.

## Nilai yang dicatat

| Nilai | Satuan/format | Langkah |
|---|---|---|
| OS+versi, NIC, kecepatan tautan, build (dev-hooks), sink aktif | teks | 0 |
| Metode waktu (A/B), sumber sinkronisasi, ε sebelum dan sesudah | teks, ms | semua |
| RTT LAN: min/median/p95/maks; throughput mentah | ms; Mbit/s | GF-PERF.1 |
| p95 dan maks latensi input tanpa beban; jumlah event; seq hilang/ganda | ms; bilangan | GF-PERF.2 |
| p95 dan maks latensi input saat 1 GiB; laju transfer; SHA-256 cocok | ms; MB/s; ya/tidak | GF-PERF.3 |
| Waktu pelepasan per percobaan (varian a, b, b1), kembali lokal (b1, c); jumlah percobaan; maksimum | ms | GF-PERF.4 |
| Input lama dieksekusi setelah lease mati | bilangan | GF-PERF.4d |
| Rute lambat: p95/maks latensi per kondisi; `expired`; laju efektif; ambang yang ditetapkan | ms; bilangan; KiB/s | GF-PERF.5 |
| Wi-Fi dan Tailscale direct: RTT, p95 + ε tanpa beban dan saat berkas; ambang yang ditetapkan; standar/pita Wi-Fi | ms; teks | GF-PERF.6 |

## Kriteria lulus

1. X-PERF-P95-LAN: p95 + ε ≤ 20 ms (GF-PERF.2) dengan metode A, sink native terbukti, nol `seq` hilang/ganda, ≥ 10.000 event.
2. X-PERF-P95-1GIB: p95 + ε ≤ 40 ms (GF-PERF.3), hash berkas cocok, nol `expired`.
3. X-PERF-RELEASE-CABLE: tiap percobaan GF-PERF.4a, b, b1 (kedua arah), dan c: nilai terukur + 200 ms ≤ 2 detik, pada semua percobaan (bukan rata-rata); nol input lama dieksekusi.
4. X-PERF-SLOW-ROUTE: ambang tertulis ada dan terpenuhi pada metode A; nol `expired`; nol input hilang/ganda; angka laju efektif tercatat.
5. X-PERF-WIFI-TS (GF-PERF.6, Wi-Fi satu AP dan Tailscale direct): ambang p95 tertulis pemilik produk ada sebelum run dan p95 + ε ≤ ambang pada kedua jalur dengan metode A; jalur direct terbukti `tailscale ping` sebelum dan sesudah; nol `seq` hilang/ganda; nol `expired`; hash berkas cocok saat berkas mengalir. Tanpa ambang tertulis X-PERF-WIFI-TS tidak dapat dinyatakan lulus.
Tes otomatis atau L-14/L-07 tidak dihitung.

## Sel matriks yang ditutup

Tidak ada sel grid yang ditutup gerbang ini (GF-PERF tidak menutup `os/role/feature/route` mana pun). Butir Tabel B: X-PERF-P95-LAN (GF-PERF.2), X-PERF-P95-1GIB (GF-PERF.3), X-PERF-RELEASE-CABLE (GF-PERF.4), X-PERF-SLOW-ROUTE (GF-PERF.5), X-PERF-WIFI-TS (GF-PERF.6). Rujuk `docs/matriks-kemampuan.md`.

## Bila gagal

Catat percobaan yang gagal dengan nilai mentah, log, versi, dan ε; butir terkait `gagal` (tanpa klaim parsial). Jangan menyetel ulang target atau menghapus percobaan lambat; bila pengukuran tidak sah karena metode waktu belum tersedia, status `belum dikerjakan` atau `terblokir-manusia` sesuai penyebab, bukan `lulus`. Target adalah "target awal": mengubah ambang adalah keputusan pemilik produk dan harus tertulis sebelum run berikutnya.

## Lembar hasil

```
Tanggal:                Commit:               Penguji:
Pengendali: OS+versi:      NIC/tautan:          Tujuan: OS+versi:      NIC/tautan:
Build (dev-hooks):        Sink aktif (native/record):      Adaptor (bukti atau "tidak dapat dibuktikan"):
Metode waktu: A | B     Sumber sinkronisasi:      epsilon awal=  ms  akhir=  ms
GF-PERF.1 : RTT min/med/p95/maks=          throughput=
GF-PERF.2 : event=    p95=  ms   maks=  ms   seq hilang/ganda=      -> X-PERF-P95-LAN:
GF-PERF.3 : p95=  ms   maks=  ms   laju=  MB/s  SHA cocok?  expired=   -> X-PERF-P95-1GIB:
GF-PERF.4 : (a) n=  maks=  ms   (b) n=  maks=  ms   (b1 masuk) n=  maks=  ms   (b1 keluar) n=  maks=  ms   (c) n=  maks=  ms   input lama=
            perintah rujukan awal:                -> X-PERF-RELEASE-CABLE:
GF-PERF.5 : rute= Tailscale relay | BLE    RTT=
            ambang input ditetapkan pemilik (ms):           
            tanpa beban p95=   ClipData p95=   berkas p95=   expired=   laju=  KiB/s   -> X-PERF-SLOW-ROUTE:
GF-PERF.6 : ambang Wi-Fi=  ms  ambang TS direct=  ms (ditetapkan pemilik sebelum run)   -> X-PERF-WIFI-TS:
            Wi-Fi: RTT=   p95+eps tanpa beban=   saat berkas=   seq hilang/ganda=   expired=
            TS direct (tailscale ping direct?): RTT=   p95+eps tanpa beban=   saat berkas=   seq hilang/ganda=   expired=
```
