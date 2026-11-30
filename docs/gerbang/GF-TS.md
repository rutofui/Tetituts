# GF-TS: Tailscale pada dua jaringan, termasuk pengukuran lease rute lambat

Status gerbang: belum dijalankan (tidak ada perangkat). Jangan ubah status sel matriks dari bukti lokal.

## Tujuan

Membuktikan bahwa dua perangkat pada tailnet yang sama tetapi pada jaringan fisik berbeda dapat berpasangan dan bekerja lewat IP tailnet dan nama MagicDNS, pada jalur direct maupun relay; bahwa port yang ditolak (grants/firewall) didiagnosis dengan benar; dan mengukur apakah parameter lease rute lambat bertahan di relay nyata. Kriteria sumber: `BUILDING_PLAN.md` bagian 2 (baris Tailscale), bagian 8 (baris "Persetujuan dan rute", "Respons input"), plan D-05 butir 3. Bukti lokal L-13 (Tailscale pada Mac yang sama) hanya membuktikan penguraian `tailscale status --json`, pemilihan alamat, dan bind; lalu lintas tidak melewati tailnet, jadi bukan bukti gerbang ini.

## Perangkat dan prasyarat

- Minimal 2 perangkat pada satu tailnet, ditempatkan pada dua jaringan fisik berbeda (mis. LAN rumah dan jaringan lain/hotspot) sehingga tidak berbagi segmen. Catat OS+versi tiap perangkat; gerbang ini menutup sel `<os>/*/*/tailscale` hanya untuk OS yang ikut.
- Klien Tailscale aktif dan masuk tailnet di kedua perangkat (H-5; `tailscale ip -4` mengembalikan alamat). Akun/tailnet adalah langkah manusia.
- Akses mengubah kebijakan tailnet (grants/ACL) dan firewall OS tujuan, untuk GF-TS.6. Tanpa akses itu GF-TS.6 `terblokir-manusia`.
- Cara memaksa jalur relay: tailnet/jaringan yang memblokir UDP langsung (mis. NAT keras, UDP keluar diblokir) atau menunggu jalur direct belum terbentuk; hasilnya dibuktikan dengan `tailscale ping`, bukan diasumsikan. Bila relay tidak dapat dibentuk, GF-TS.4 dan GF-TS.7 `terblokir-manusia`.
- Pairing kode 6 digit sudah dikerjakan di jaringan ini (jendela 60 detik lewat aksi eksplisit). Pairing Tetituts tetap diperlukan di atas Tailscale.
- Port aplikasi: bawaan `24832` (`desktop/src/profile.rs:16`, `desktop/src/peer.rs:27`). Penerima dibuka pada port itu; grants harus sempit (`tcp:24832`), bukan semua port.
- Build ukur lease (GF-TS.7): build dengan fitur `dev-hooks` (K-9) hanya untuk pengukuran; langkah fungsional memakai build tanpa `dev-hooks`. Cap waktu pada log `TETITUTS_LATENCY_LOG` memakai jam monotonik per host: jangan membandingkan cap dua host.

## Langkah 0: bangun dan luncurkan

1. Di TIAP perangkat, bangun aplikasi desktop di perangkat itu: `cargo build --locked --manifest-path desktop/Cargo.toml` (rincian per OS: Langkah 0 runbook OS-nya, yaitu [GF-MAC2](GF-MAC2.md), [GF-WIN](GF-WIN.md), [GF-X11](GF-X11.md), [GF-WL](GF-WL.md)).
2. Luncurkan dengan port bawaan. Pastikan Tailscale terdeteksi: bagian Tailscale di panel koneksi (WS-53) menampilkan status klien, IP, dan nama MagicDNS diri (deteksi lewat `tailscale status --json`, batas 2 detik, `src/tailscale.rs:42,468`). Catat keadaan yang tampil. Catatan: `TailscaleView` tidak membedakan "belum login" dari "mati" (papan, KENDALA WS-16); jangan menilai itu sebagai cacat gerbang bila memang batas kontrak.
3. Pastikan adaptor native terpilih: menunggu WS-40; belum ada diagnostik adaptor di plan, jadi tidak ada nama flag yang dikarang. Catat apa yang tampil (label `AppState.support`) dan hasil gerbang fungsi OS terkait. Bila tidak dapat dibuktikan, tulis "tidak dapat dibuktikan"; gerbang tidak lulus.
4. Catat dari `tailscale status` dan `tailscale ip -4`: IP tailnet tiap perangkat, nama MagicDNS, dan apakah peer terlihat online.

## Langkah uji

- **GF-TS.1 dua jaringan berbeda.** Pastikan kedua perangkat pada jaringan fisik berbeda (catat SSID/ISP/alamat publik yang tampak). Pastikan mDNS tidak menemukan perangkat lain (kandidat LAN kosong) sehingga jalur memang bukan LAN.
- **GF-TS.2 IP tailnet.** Di pengendali, buka alamat manual `100.x.y.z` (+ port; coba juga tanpa port) lalu pasangkan dan pindahkan fokus. Harapan: berhasil; rute tercatat `tailscale` (kelas rute: direct = cepat, relay/tak diketahui = lambat, `src/routes.rs:397-411`). Ulangi dengan alamat IPv6 tailnet bila ada (`[fd7a:...]:24832`).
- **GF-TS.3 MagicDNS.** Ganti ke nama MagicDNS (`nama.tailnet.ts.net`, `nama-perangkat` bila singkatan dipakai) dengan port. Harapan: nama diurai dan koneksi berhasil; peer yang sama (satu fingerprint) tidak menghasilkan dua entri setelah autentikasi. Matikan MagicDNS (atau pakai nama yang salah) dan ulangi: harapan `NameNotResolved`, sementara IP tailnet tetap berhasil (memisahkan masalah nama dari konektivitas).
- **GF-TS.4 direct dan relay.** Dengan `tailscale ping <peer>` catat jalur yang dilaporkan (direct / relay DERP / peer-relay) sebelum dan sesudah tiap uji. Jalankan GF-TS.2 sekali pada jalur direct dan sekali pada jalur relay. Harapan: kedua jalur berfungsi; kelas rute (cepat/lambat) yang ditampilkan atau dipakai engine sesuai jalur (`tailscale_direct` dari `CurAddr`/`Relay`, `src/tailscale.rs:272-276`). Bila UI/engine tidak menampilkan kelas rute, catat "tidak tampil"; jangan menyimpulkan.
- **GF-TS.5 daftar peer tailnet.** Pada panel Tailscale gunakan "Cari di Tailscale" (status juga dibaca otomatis saat start dan tiap 60 detik, perbaikan akhir 1 C-1). Harapan: peer online dengan IP Tailscale muncul sebagai kandidat; peer offline tidak; peer yang sudah tersambung lewat tailnet bertanda sudah dipasangkan.
- **GF-TS.5b fallback otomatis (C-1).** Pasangkan dua perangkat di LAN yang sama (pengendali = peran pengendali aktif), lalu pindahkan tujuan ke jaringan lain yang hanya terjangkau lewat tailnet, tanpa pairing ulang. Harapan: dalam ±2 menit (probe 60 s + backoff dial) pengendali tersambung lagi dengan rute `tailscale`; setelah restart pengendali, sambungan kembali lewat IP tailnet yang sama. Catat waktu sampai tersambung.
- **GF-TS.6 port ditolak.** Tiga variasi, masing-masing pulih sesudahnya: (a) cabut grant `tcp:24832` dari pengendali ke tujuan di kebijakan tailnet; (b) tutup port itu di firewall OS tujuan; (c) hentikan aplikasi tujuan sementara klien Tailscale tetap hidup. Di tiap variasi jalankan aksi diagnosis di panel koneksi (WS-53; nama tombol menunggu WS-53; perintah IPC `diagnose`, `desktop/src/cmd_net.rs:35`, pada commit dasar 761a8b1 masih kerangka yang selalu `not_available`, jadi sampai WS-40/WS-53 mengisinya GF-TS.6 `belum dikerjakan`) ke alamat tujuan, dan `tailscale ping`. Harapan: `tailscale ping` berhasil di (b) dan (c) tetapi koneksi aplikasi gagal; kode `DiagCode` dan saran (`src/netdiag.rs:32`) berbeda dan tidak menyimpulkan satu penyebab tunggal (`Timeout` atau `Refused` menurut cara pemblokiran: catat, jangan memaksa). Saran menyebut memeriksa grants, firewall, dan bind. Pulihkan grants/firewall, ulangi: koneksi kembali berhasil.
- **GF-TS.7 pengukuran lease rute lambat (relay).** Hanya di jalur relay yang terbukti (GF-TS.4). Nilai bawaan yang diuji: masa lease 1500 ms, heartbeat 400 ms, tenggat grant 1500 ms (`LEASE_SLOW_DEFAULT`, `src/proto.rs:1105-1109`, dipakai lewat `routes::params`, `src/routes.rs:426-433`); potongan `Part` 2 KiB (`src/proto.rs:38`); buffer kirim soket kendali 8 KiB (`src/link.rs:221`); tenggat I/O data 120 s (`src/routes.rs:50`); batas berkas 5 MiB (`src/proto.rs:1077`); ClipData ≤ 1 MiB (`max_clip_text_bytes`, `src/proto.rs:1081`). Kondisi jaminan lease: RTT harus di bawah separuh masa lease, yaitu < 750 ms (papan, ERATA `ControllerLease`). Ukur:
  1. RTT jalur: `tailscale ping -c 30 <peer>`; catat min/median/p95/maks.
  2. Dengan fokus pada tujuan, pertahankan lease aktif sekurangnya 30 menit (usulan runbook; ubah bila pemilik produk menetapkan lain) tanpa aksi pengguna: hitung peristiwa lease `expired`/`ended` pada log (build `dev-hooks`, `TETITUTS_LATENCY_LOG`, K-9) atau pada indikator aplikasi.
  3. Selama masa itu, kirim ClipData sekitar 1 MiB (teks) dan satu berkas sekitar 5 MiB lewat relay; catat durasi transfer dan jumlah `expired`. Muatan efektif rute lambat diperkirakan ~4-6 KiB per RTT di Linux (papan, ERATA R-3); catat laju nyata (KiB/s).
  4. Waktu dari permintaan lease sampai `Grant` (dari log), terhadap tenggat grant 1500 ms.
  5. Bekukan proses tujuan (`kill -STOP`/suspend) tanpa menutup TCP: ukur waktu pengendali kembali ke mode lokal menurut AP ([README.md](README.md), "Aturan ukur pelepasan"; acuan = saat proses dibekukan; rute lambat: lulus bila waktu terukur + 400 ms ≤ 2 detik; masa lease rute lambat 1500 ms). Lanjutkan (`kill -CONT`); sesi lama tidak boleh aktif lagi.
  Bila `expired` muncul pada kondisi RTT < 750 ms, atau waktu terukur + 400 ms > 2 s, catat nilai terukur dan nyatakan gagal. Bila RTT p95 relay ≥ 750 ms (di luar kondisi jaminan lease), run itu tidak menilai X-LEASE-SLOW-TS: catat angkanya, tulis GF-TS.7 `belum dikerjakan` dengan catatan "kondisi RTT p95 < 750 ms tidak tercapai", dan ulangi di lingkungan relay lain (lokasi/DERP lain); angka tetap dilaporkan sebagai masukan D-05; mengubah parameter (batas atas masa lease 1500 ms, D-05) adalah keputusan desain di luar gerbang ini.
- **GF-TS.8 ulang fitur per OS peserta.** Untuk setiap OS yang ikut (OS tiap perangkat dicatat di lembar hasil), ulangi pada rute `tailscale` subset fitur minimum: `controller/capture`, `target/inject`, `both/clipboard_text`, `both/clipboard_files`, `both/file_transfer` (sampai batas 5 MiB pada relay; di direct batas rute cepat), `both/drop_zone`. `controller/broadcast` hanya bila diulang dengan bukti subset (≥ 3 perangkat, matriks Aturan 3c) dan `both/drag_native` hanya bila blok GF-DRAG diulang di rute ini (lembar terpisah); `drag_native` tetap membutuhkan GF-DRAG. Prosedur dan kriteria tiap fitur mengikuti langkah runbook gerbang OS yang dirujuk tabel "Sel matriks yang ditutup" runbook itu (GF-MAC2/WIN/X11/WL), dengan dua penyesuaian rute: berkas ≤ 5 MiB di relay (batas rute lambat), dan pelepasan menurut AP dengan + 200 ms di direct dan + 400 ms di relay. Hasil dicatat per sel dan per jalur (direct/relay).

## Nilai yang dicatat

| Nilai | Satuan/format | Langkah |
|---|---|---|
| OS+versi, jaringan fisik, IP tailnet, nama MagicDNS | teks | 0, GF-TS.1 |
| Jalur dari `tailscale ping` (direct/relay/peer-relay) | teks per uji | GF-TS.4 |
| Hasil IP tailnet, MagicDNS (benar dan salah) | ya/tidak + kode | GF-TS.2, .3 |
| Kode `DiagCode` dan saran per variasi penolakan port | kode + teks | GF-TS.6 |
| RTT relay: min/median/p95/maks | ms | GF-TS.7.1 |
| Jumlah `expired`/`ended` selama durasi pengukuran | bilangan, menit | GF-TS.7.2-.3 |
| Waktu request sampai Grant | ms | GF-TS.7.4 |
| Laju transfer ClipData/berkas relay | KiB/s | GF-TS.7.3 |
| Waktu kembali lokal saat tujuan dibekukan | ms | GF-TS.7.5 |
| Hasil per fitur per OS pada rute tailscale | lulus/gagal | GF-TS.8 |

## Kriteria lulus

1. GF-TS.2 dan .3 berhasil pada dua jaringan fisik berbeda (kandidat LAN kosong terbukti); pairing berhasil.
2. GF-TS.4: jalur direct dan relay masing-masing terbukti oleh `tailscale ping` dan masing-masing berfungsi.
3. GF-TS.6: tiga variasi menghasilkan diagnosis yang membedakan dan tidak menuduh penyebab tunggal; pulih setelah dipulihkan.
4. GF-TS.7: pada relay dengan RTT p95 < 750 ms: nol `expired` selama pengukuran termasuk saat ClipData ~1 MiB dan berkas ~5 MiB; request → `Grant` ≤ 1500 ms pada semua permintaan; kembali lokal saat tujuan dibekukan dengan waktu terukur + 400 ms ≤ 2 detik (AP); sesi lama tidak aktif sesudah dilanjutkan. Nilai terukur dicatat sebagai angka akhir rute lambat Tailscale. RTT p95 ≥ 750 ms: tidak dinilai (lihat GF-TS.7), bukan lulus.
5. GF-TS.8: untuk tiap fitur × OS yang diulang, kriteria terukur langkah runbook OS yang sama terpenuhi (mis. 0 tuts hilang/ganda dari 200 karakter, selisih posisi ≤ 1 px, hash sumber = tujuan, pelepasan menurut AP dengan penyesuaian rute). Sel `<os>/<role>/<feature>/tailscale` naik hanya untuk fitur × OS yang `lulus` di sini dan di gerbang fungsi OS-nya.
Tes otomatis atau L-13 tidak dihitung.

## Sel matriks yang ditutup

Sel grid (matriks, Aturan 3): `macos/*/*/tailscale`, `windows/*/*/tailscale`, `linux/*/*/tailscale`, `linux_wayland/*/*/tailscale`, masing-masing hanya untuk OS yang ikut dan fitur yang diulang (GF-TS.8) dan lulus; syarat kedua: gerbang fungsi OS terkait juga lulus. Butir Tabel B: X-TS-MAGICDNS (GF-TS.3), X-TS-IP (GF-TS.2), X-TS-DIRECT dan X-TS-RELAY (GF-TS.4), X-TS-PORT-DENIED (GF-TS.6), X-LEASE-SLOW-TS (GF-TS.7). Rujuk `docs/matriks-kemampuan.md`.

## Bila gagal

Catat langkah, kode galat, keluaran `tailscale status`/`ping`, dan log; butir `gagal` (tanpa klaim parsial); Status gerbang sel `…/tailscale` terkait tetap `menunggu-gerbang`. Bedakan kegagalan lingkungan (kebijakan tailnet, NAT) dari cacat aplikasi dan ulangi di lingkungan lain, bukan menyatakan lulus. Bila X-LEASE-SLOW-TS gagal, laporkan angka terukur ke pemilik keputusan D-05 (parameter rute lambat); jangan mengubah parameter di runbook ini.

## Lembar hasil

```
Tanggal:                Commit:               Penguji:
Perangkat 1: OS+versi:      jaringan fisik:      IP tailnet:      MagicDNS:
Perangkat 2: OS+versi:      jaringan fisik:      IP tailnet:      MagicDNS:
Build fungsional (tanpa dev-hooks?):   Build ukur (dev-hooks):   Adaptor terpilih (bukti atau "tidak dapat dibuktikan"):
GF-TS.1 :        GF-TS.2 (v4/v6) :        GF-TS.3 (benar/salah) :
GF-TS.4 : ping direct=    ping relay=    hasil direct=    hasil relay=
GF-TS.5 :
GF-TS.6 : (a) kode=  saran=    (b) kode=  saran=    (c) kode=  saran=    pulih=
GF-TS.7 : RTT min/med/p95/maks=      durasi=  menit  expired=      request->Grant=  ms
          ClipData ~1 MiB: durasi=   expired=      berkas ~5 MiB: durasi=   expired=   laju=  KiB/s
          beku->kembali lokal=  ms     sesi lama aktif lagi? 
GF-TS.7 : RTT p95 < 750 ms tercapai? (bila tidak: belum dikerjakan, ulangi di lingkungan lain)
GF-TS.8 : fitur x OS x jalur (direct/relay) ->  lulus | gagal | belum dikerjakan (tidak diulang)
Butir Tabel B: X-TS-MAGICDNS=  X-TS-IP=  X-TS-DIRECT=  X-TS-RELAY=  X-TS-PORT-DENIED=  X-LEASE-SLOW-TS=
```
