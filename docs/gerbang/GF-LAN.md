# GF-LAN: mDNS pada LAN nyata, multicast diblokir, cabut kabel, banyak tujuan

Status gerbang: belum dijalankan (tidak ada perangkat). Jangan ubah status sel matriks dari bukti lokal.

## Tujuan

Membuktikan di jaringan nyata (bukan loopback atau dua profil satu Mac) bahwa: (a) dua perangkat saling menemukan lewat mDNS/DNS-SD `_tetituts._tcp.local.` (`src/discovery.rs:13`); (b) saat multicast diblokir, koneksi lewat IP/hostname manual tetap berhasil dan galat dibedakan dengan benar; (c) cabut kabel/putus jaringan melepas input dan pulih; (d) satu pengendali mengendalikan tiga tujuan fisik (`X-MULTI-3`, WAJIB; plan "Pemetaan kriteria plan asal bagian 8", baris "Banyak perangkat": "Tiga tujuan fisik"). Kriteria sumber: `BUILDING_PLAN.md` bagian 2 dan bagian 8 (baris "Persetujuan dan rute" dan "Putus sambungan"). Bukti lokal L-12 (dua profil satu host) bukan pengganti.

## Perangkat dan prasyarat

- Minimal 2 perangkat pada satu segmen L2/L3 yang sama (kabel Ethernet untuk langkah cabut kabel; satu perangkat boleh Wi-Fi untuk langkah mDNS). GF-LAN.9 WAJIB 4 perangkat nyata (1 pengendali + 3 tujuan; campur OS disarankan); tanpa itu GF-LAN.9 `belum dikerjakan` dan GF-LAN tidak lulus. Catat OS dan versi tiap perangkat di lembar hasil: gerbang ini memenuhi syarat rute `lan` hanya untuk OS peserta (definisi di "Sel matriks yang ditutup"). Untuk mencakup lebih dari dua OS, satu run boleh memuat beberapa blok Perangkat 1/2: satu blok GF-LAN.1-.8 per pasangan (mis. blok 1 macOS + Windows, blok 2 Linux X11 + Linux Wayland).
- Akses ke router/AP atau switch yang dapat memblokir multicast (mis. "AP/client isolation", IGMP snooping tanpa querier, VLAN terpisah, atau aturan firewall UDP 5353). Bila tidak ada, GF-LAN.4 berstatus `terblokir-manusia` (bukan lulus).
- Pairing kode 6 digit antar dua perangkat (jendela pemasangan hanya dibuka aksi eksplisit, 60 detik; aksi UI "Izinkan pemasangan (60 detik)" per plan WS-50). Kedua perangkat sudah dipasangkan sebelum langkah GF-LAN.5.
- Izin OS yang relevan: macOS "Jaringan Lokal" (H-1b); firewall OS membolehkan TCP masuk pada port aplikasi (bawaan `24832`, `desktop/src/profile.rs:16`, `desktop/src/peer.rs:27`) dan UDP 5353 mDNS.
- Build: aplikasi desktop tanpa `dev-hooks` untuk SEMUA langkah GF-LAN (tidak ada log lease di build ini, dan GF-LAN tidak membutuhkannya). Waktu pelepasan di GF-LAN.6, .8, dan .9 diukur menurut AP ([README.md](README.md), "Aturan ukur pelepasan": rekaman dengan jam tampil + penampil input mentah di tujuan). Angka latensi dan pelepasan dengan log (build `dev-hooks`) hanya di GF-PERF.
- Alat: perekam layar/kamera (≥ 30 fps, 60 fps disarankan) dan penampil input mentah di tiap tujuan (lihat AP).

## Langkah 0: bangun dan luncurkan

1. Di TIAP perangkat, bangun aplikasi desktop di perangkat itu sendiri: `cargo build --locked --manifest-path desktop/Cargo.toml` (rincian per OS: Langkah 0 runbook OS-nya, yaitu [GF-MAC2](GF-MAC2.md) (bundel bertanda tangan lewat `desktop/packaging/install-dev.sh`), [GF-WIN](GF-WIN.md) (MSVC, WebView2), [GF-X11](GF-X11.md) (paket Tauri Linux), [GF-WL](GF-WL.md) (fitur `wayland`, `experimental.wayland`)). Build tanpa `dev-hooks`.
2. Luncurkan dengan port bawaan. Satu instans per perangkat (tanpa `--profile` ekstra), supaya hasil tidak tercampur dengan instans lain.
3. Pastikan adaptor native terpilih: menunggu WS-40 (pemilihan adaptor per OS lewat `cfg` di `desktop/src`). Plan tidak menetapkan diagnostik yang melaporkan adaptor terpilih, jadi nama diagnostik/flag tidak dikarang di sini. Catat apa yang tampil di aplikasi (label dukungan dari `AppState.support`, WS-53) dan hasil gerbang fungsi OS terkait (GF-MAC2/GF-WIN/GF-X11/GF-WL). Bila adaptor yang terpilih tidak dapat dibuktikan, tulis "tidak dapat dibuktikan"; gerbang tidak lulus.
4. Catat: OS+versi, nama host, alamat IP (`ipconfig`/`ip addr`/`ifconfig`), jenis antarmuka (kabel/Wi-Fi).

## Langkah uji

- **GF-LAN.1 mDNS aktif, kedua arah.** Dua perangkat pada segmen yang sama, multicast normal. Di tiap perangkat, buka daftar penemuan. Harapan: perangkat lain muncul dengan nama perangkatnya; perangkat sendiri tidak muncul sebagai kandidat (iklan ber-`id` sendiri diabaikan, D-14); alamat Tailscale tidak ikut diiklankan (`src/discovery.rs:280,302`, rentang `100.64.0.0/10` dan `fd7a:115c:a1e0::/48`). Dari luar aplikasi, bila alat tersedia, `dns-sd -B _tetituts._tcp` (macOS) / `avahi-browse -r _tetituts._tcp` (Linux) menunjukkan layanan yang sama; catat keluarannya.
- **GF-LAN.2 hubungkan dari hasil penemuan.** Pasangkan (kode 6 digit cocok di kedua layar, setuju di kedua sisi), lalu pindahkan fokus ke tujuan. Harapan: input mencapai tujuan; indikator rute `lan`.
- **GF-LAN.3 dua instans nama sama.** Beri dua perangkat nama perangkat yang sama (atau catat bila hostname sama). Harapan: keduanya tetap tampil sebagai dua entri terpisah (nama host unik `tetituts-<id8>.local.`, D-14), tanpa saling menimpa.
- **GF-LAN.4 multicast diblokir.** Blokir multicast antar kedua perangkat (client isolation/aturan firewall), mulai ulang penemuan. Harapan: kandidat tidak muncul (bukan galat aplikasi). Lalu masukkan alamat manual: (a) IP numerik + port; (b) hostname + port; (c) IP tanpa port (port bawaan). Harapan: koneksi dan pairing berhasil lewat jalur manual; peer yang sudah dipasangkan mengingat alamat terakhir (`last:<alamat>`, `src/routes.rs:64`). Catat bahwa pembedaan "sudah dipasangkan" vs "ditemukan" tampil benar.
- **GF-LAN.5 pesan galat dibedakan.** Dari pengendali, jalankan aksi diagnosis di panel koneksi (WS-53; nama tombol menunggu WS-53, jangan dikarang) untuk tiap kondisi. Aksi itu memanggil perintah IPC `diagnose` (`desktop/src/cmd_net.rs:35`), yang pada commit dasar 761a8b1 masih kerangka dan selalu mengembalikan `not_available`; sampai WS-40/WS-53 mengisinya, langkah ini `belum dikerjakan` (bukan `gagal`). harapan kode (`src/netdiag.rs:32`, `DiagCode`) dan saran yang berbeda:
  1. nama tidak ada (mis. `tidak-ada.invalid:24832`) → `NameNotResolved` (atau `NoAddresses`);
  2. IP tak ada rute/tidak menjawab (mis. alamat tak terpakai di subnet, paket jatuh) → `Timeout` (batas 3 s resolve dan 3 s sambung, `src/netdiag.rs:79-84`);
  3. perangkat hidup tetapi aplikasi tujuan tidak berjalan/port salah → `Refused`;
  4. tujuan berjalan tetapi identitas belum dipasangkan/tak dipercaya (hapus kepercayaan di tujuan, atau pakai perangkat tak dipasangkan) → `UntrustedPeer` atau `HandshakeFailed`;
  5. firewall menolak aktif → `PermissionDenied`/`Refused` menurut OS: catat kode yang muncul, jangan memaksa ke satu penyebab.
  Catat teks saran yang tampil di UI untuk tiap kasus.
- **GF-LAN.6 cabut kabel.** Pasangan sudah dipasangkan; kabel Ethernet salah satu sisi (pilih pengendali, lalu ulangi dengan tujuan). Tahan satu tuts modifier dan satu tombol mouse di fokus tujuan, lalu cabut kabel. Harapan: tujuan melepas semua tuts dan tombol milik sesi dan pengendali kembali ke mode lokal, masing-masing dengan waktu terukur + 200 ms ≤ 2 detik menurut AP (acuan = saat kabel dicabut, terlihat di rekaman yang sama dengan penampil input mentah di tujuan). 5 percobaan per sisi. Angka dengan log lease ada di GF-PERF.4, bukan di sini.
- **GF-LAN.7 pulih.** Pasang kembali kabel. Harapan: status peer kembali online tanpa pairing ulang; fokus tidak otomatis kembali ke tujuan (lease tidak diminta ulang otomatis, D-05); pengguna melintas lagi dan input diterima; tidak ada input lama yang terkirim.
- **GF-LAN.8 pencabutan Wi-Fi.** Ulangi GF-LAN.6 memutus Wi-Fi (bukan kabel) pada satu perangkat Wi-Fi. Harapan sama.
- **GF-LAN.9 Banyak tujuan (`X-MULTI-3`, WAJIB).** Pengendali A + tiga tujuan fisik B, C, D (4 perangkat nyata; OS tiap perangkat dicatat), semua di rute `lan`. B, C, dan D masing-masing hanya dipasangkan ke A (tidak saling dipasangkan; buktikan dari daftar peer di B dan C). Tata letak di A berderet: A | B | C | D. Siapkan penampil input mentah dan editor di tiap tujuan, dan rekam (60 fps) layar semua perangkat.
  a. **Fokus berantai.** Dari A lintasi tepi ke B, lalu langsung B → C → D, lalu D → C → B → A, tanpa kembali ke A di antaranya; di tiap tujuan ketik 50 karakter acak. 5 putaran. Ukur dari rekaman selang dari kursor menyentuh tepi sampai kursor tampil di tujuan berikutnya.
  b. **Clipboard dan file lewat hub.** Salin teks Unicode ~1 KiB (beraksen, CJK, emoji) di B, tempel di C. Salin tiga berkas (satu ~10 MiB, satu folder bertingkat, satu bernama Unicode) di B, tempel di C. Lalu dari B, jatuhkan berkas ~10 MiB lain (nama unik, mis. `gflan9b-<tanggal>.bin`) ke zona drop dengan tujuan C (dipilih dari Roster di B); hitung SHA-256 di B dan C, lalu cari nama berkas itu di seluruh disk A (macOS/Linux: `find / -name 'gflan9b-*' 2>/dev/null`; Windows: `where /r C:\ gflan9b-*`) termasuk direktori data aplikasi. B dan C hanya terhubung lewat A. **Bukti kuat (kriteria 6b):** pencarian nama berkas sesudah transfer hanya menangkap sisa yang tidak dihapus; berkas sementara yang sudah dihapus lolos. Karena itu, SEBELUM menjatuhkan berkas, mulai pantau penulisan berkas di A dan hentikan setelah transfer selesai: macOS `sudo fs_usage -w -f filesystem` disaring ke proses aplikasi (nama proses atau PID); Linux `sudo inotifywait -m -r -e create,modify,moved_to` pada direktori data aplikasi, direktori sementara (`$TMPDIR`, `/tmp`) dan folder penerimaan A; Windows Process Monitor dengan filter Process Name = proses aplikasi dan Operation `CreateFile`/`WriteFile`. Simpan log pantauan. Jalankan juga pencarian nama berkas dengan hak admin/root (`sudo`; Windows: shell "Run as administrator") agar direktori yang dilindungi ikut terperiksa.
  c. **Broadcast ke subset.** Broadcast ke {B, C}, ketik 100 karakter acak; lalu Broadcast ke {C, D}, ketik 100 karakter.
  d. **Satu tujuan lambat/putus.** (1) Broadcast ke {B, C, D} sambil mengetik 100 karakter; di tengahnya cabut kabel D selama 10 detik, lalu pasang lagi. (2) Ulangi dengan membekukan aplikasi di D (`kill -STOP <pid>` di macOS/Linux; Windows: `PsSuspend` Sysinternals atau Resource Monitor → Suspend Process) selama 10 detik, lalu lanjutkan. (3) Fokus pada D (bukan Broadcast), bekukan D, lalu pindahkan fokus ke C lewat pemilih perangkat dan ketik 50 karakter.

## Nilai yang dicatat

| Nilai | Satuan/format | Langkah |
|---|---|---|
| OS+versi, jenis antarmuka, IP tiap perangkat | teks | 0 |
| Kandidat terlihat tiap sisi (ya/tidak), nama tampil | teks | GF-LAN.1, .3 |
| Keluaran `dns-sd`/`avahi-browse` (bila ada) | teks | GF-LAN.1 |
| Cara multicast diblokir (perangkat/aturan) | teks | GF-LAN.4 |
| Koneksi manual berhasil: IP / hostname / IP tanpa port | ya/tidak | GF-LAN.4 |
| `DiagCode` dan saran per kasus galat | kode + teks | GF-LAN.5 |
| Waktu pelepasan tuts, waktu kembali lokal (mentah dan + 200 ms) | ms, menurut AP (rekaman, bukan log) | GF-LAN.6, .8 |
| Pulih tanpa pairing ulang | ya/tidak | GF-LAN.7 |
| OS tiap peserta (syarat rute `lan` per OS; hanya dari blok Perangkat 1/2) | teks | 0, GF-LAN.1-.5 |
| Karakter hilang/ganda per tujuan; selang perpindahan tujuan-ke-tujuan | bilangan; ms | GF-LAN.9a |
| Hash teks dan berkas B → C (clipboard dan zona drop); daftar peer B dan C; berkas zona drop ditemukan di disk A (ya/tidak, pencarian dengan hak admin/root); jumlah penulisan berkas oleh proses aplikasi di A selama transfer zona drop menurut log pantauan (alat, jalur log) | hex; teks | GF-LAN.9b |
| Karakter diterima per tujuan saat Broadcast | bilangan | GF-LAN.9c, .9d |
| Input lama di D, tuts tersangkut di D, waktu pelepasan D dan kembali lokal A (AP) | bilangan; ms | GF-LAN.9d |

## Kriteria lulus

Semua berikut harus terpenuhi pada run yang dicatat; satu gagal = gerbang `gagal`. Butir 1-5 dinilai per blok Perangkat 1/2 (tiap blok yang dicatat harus memenuhinya); butir 6 sekali per run:
1. GF-LAN.1-.3: kedua perangkat saling terlihat; tidak ada entri diri sendiri; koneksi dari hasil penemuan berhasil dengan indikator rute `lan` (.2); dua perangkat bernama sama tampil sebagai dua entri terpisah (.3).
2. GF-LAN.4: dengan multicast terbukti terblokir (kandidat tidak muncul), koneksi manual IP dan hostname berhasil.
3. GF-LAN.5: lima kasus galat menghasilkan kode yang membedakan minimal: nama gagal diurai, habis waktu, ditolak, dan TLS tidak dipercaya; saran berbeda dan tidak menyimpulkan satu penyebab tunggal bila tidak pasti.
4. GF-LAN.6 dan .8: pada tiap percobaan, pelepasan tuts/tombol dan kembali lokal dengan waktu terukur + 200 ms ≤ 2 detik menurut AP; nol input lama sesudah lease mati.
5. GF-LAN.7: pulih tanpa pairing ulang dan tanpa kendali otomatis.
6. GF-LAN.9 (`X-MULTI-3`), semua sub-langkah:
   - a: 0 karakter hilang/ganda di tiap tujuan; tiap perpindahan tujuan-ke-tujuan < 500 ms sejak kursor menyentuh tepi (alasan ambang: bila perpindahan menunggu lease tujuan lama habis, tunggu itu = masa lease 750 ms dikurangi waktu sejak heartbeat terakhir, heartbeat 200 ms, yaitu 550-750 ms, `src/proto.rs:1099-1103`; < 500 ms berada di bawah tunggu minimum 550 ms dengan sisa > 30 ms untuk resolusi rekaman 60 fps, jadi selang < 500 ms membuktikan perpindahan tidak menunggu lease tujuan lama habis; di LAN, grant normal jauh di bawah ini); 0 tuts tersangkut di tujuan yang ditinggalkan.
   - b: teks identik; SHA-256 ketiga berkas sumber = tujuan; zona drop B → C: SHA-256 sumber = tujuan dan berkas itu tidak ditemukan di disk A (relay tanpa staging, D-13) oleh pencarian yang dijalankan dengan hak admin/root; DAN log pantauan penulisan berkas di A selama transfer (lihat GF-LAN.9b) tidak memuat penulisan berkas data transfer oleh proses aplikasi (tidak ada berkas baru bernama `gflan9b-*` atau berkas baru sebesar data transfer di direktori data aplikasi, direktori sementara, atau folder penerimaan A; berkas log/status kecil dicatat tetapi tidak dihitung); B dan C tidak saling dipasangkan. Pencarian tanpa log pantauan bukan bukti cukup.
   - c: anggota terpilih 100/100 karakter identik; anggota tidak terpilih 0.
   - d: B dan C 100/100 karakter tanpa hilang/ganda selama D lambat/putus; UI A tetap dapat mengubah fokus/Broadcast; D ditampilkan tidak tersedia; (1) pelepasan di D dengan waktu terukur + 200 ms ≤ 2 detik menurut AP; (2) setelah D dilanjutkan, 0 input lama diterapkan di D dan 0 tuts tersangkut; (3) A kembali dapat mengirim ke C dengan waktu terukur + 200 ms ≤ 2 detik menurut AP dan C 50/50 karakter.
Tes otomatis yang lulus bukan bukti gerbang ini.

## Sel matriks yang ditutup

Syarat rute `lan` (matriks, Aturan 3b) untuk sel `macos/*/*/lan`, `windows/*/*/lan`, `linux/*/*/lan`, `linux_wayland/*/*/lan`: GF-LAN lulus dengan sekurangnya satu perangkat ber-OS itu sebagai peserta. Peserta untuk syarat rute `lan` = perangkat yang menjalankan GF-LAN.1-.5 sebagai Perangkat 1 atau 2 dengan hasil `lulus`, dengan nilai `os` matriks yang sama (`macos`, `windows`, `linux` = sesi X11, `linux_wayland` = sesi Wayland yang diuji). Keikutsertaan hanya di GF-LAN.9 tidak dihitung. Fitur tidak diulang di sini: gerbang fungsi OS (GF-MAC2, GF-WIN, GF-X11, GF-WL; `drag_native` memakai GF-DRAG) berjalan di rute `lan` dan membuktikan fiturnya; sel naik hanya bila gerbang fungsi itu juga lulus untuk langkah sel tersebut. Gerbang ini sendirian tidak menaikkan sel mana pun. Butir Tabel B: X-LAN-MDNS (GF-LAN.1-.3), X-LAN-MCAST-BLOCKED (GF-LAN.4-.5), X-LAN-CABLE (GF-LAN.6-.8), X-MULTI-3 (GF-LAN.9). Rujuk `docs/matriks-kemampuan.md`.

## Bila gagal

Catat langkah, kode galat, tangkapan layar dan log; tulis butir `gagal` (bukan parsial); Status gerbang sel `…/lan` untuk OS yang bersangkutan tetap `menunggu-gerbang` dan butir Tabel B terkait juga tetap `menunggu-gerbang` dengan Bukti "GF gagal <tanggal>, lembar hasil". Pisahkan penyebab lingkungan (AP/firewall) dari cacat aplikasi: hasil yang disebabkan lingkungan diulang di segmen lain, bukan dinyatakan lulus. Tidak ada klaim parsial.

## Lembar hasil

```
Tanggal:                Commit:               Penguji:
Build: tanpa dev-hooks [ ]
--- Blok k (salin blok ini per pasangan; satu blok GF-LAN.1-.8 per pasangan) ---
Blok k: Perangkat 1: os (matriks)=        OS+versi:        antarmuka:        IP:        nama:
        Perangkat 2: os (matriks)=        OS+versi:        antarmuka:        IP:        nama:
        Adaptor terpilih (bukti atau "tidak dapat dibuktikan"):
GF-LAN.1 : lulus|gagal|terblokir-manusia (H-n)   bukti:
GF-LAN.2 :     GF-LAN.3 :     GF-LAN.4 (a/b/c) :
GF-LAN.5 : kasus1 kode=   kasus2 kode=   kasus3 kode=   kasus4 kode=   kasus5 kode=
GF-LAN.6 : per percobaan (AP, mentah / +200 ms): lepas tuts=  ms  kembali lokal=  ms  sisi yang dicabut:
GF-LAN.7 :     GF-LAN.8 :
--- akhir blok k ---
GF-LAN.9 : A: OS=     B: OS=     C: OS=     D: OS=     B,C tidak saling dipasangkan [ ]
           a: hilang/ganda per tujuan=      selang tepi maks=  ms
           b: hash teks=   hash berkas (3)=   zona drop B->C hash cocok=   ada di disk A? (harus tidak; pencarian admin/root)=   log pantauan tulis di A (alat/jalur; berkas data transfer ditulis? harus tidak)=
           c: {B,C}= / D=     {C,D}= / B=
           d: (1) B/C=   lepas D (AP)=  ms   (2) input lama D=   tersangkut D=   (3) A->C (AP)=  ms  C=
OS peserta run ini (syarat rute lan per OS; hanya os dari blok Perangkat 1/2 dengan GF-LAN.1-.5 lulus; perangkat GF-LAN.9 saja tidak dihitung):
Butir Tabel B: X-LAN-MDNS=   X-LAN-MCAST-BLOCKED=   X-LAN-CABLE=   X-MULTI-3=
```
