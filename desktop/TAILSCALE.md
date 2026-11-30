# Tetituts lewat Tailscale (alur produk v2)

Dokumen ini menjelaskan cara menghubungkan dua PC yang berada di jaringan fisik berbeda lewat Tailscale. Tailscale hanya menyediakan konektivitas IP; Tetituts tetap memakai listener TCP/TLS dan pairing perangkatnya sendiri. Tailscale tidak menggantikan pairing atau persetujuan kendali.

## Status bukti (baca dulu)

Belum ada bukti uji Tetituts melalui dua perangkat pada tailnet, baik jalur direct maupun relay, maupun pada kondisi port ditolak. Bukti lokal L-13 hanya membuktikan penguraian `tailscale status --json`, pemilihan alamat, dan bind pada satu Mac; lalu lintas tidak melewati tailnet. Dukungan rute `tailscale` tidak boleh diklaim sebelum gerbang fisik `docs/gerbang/GF-TS.md` dijalankan dan lulus per OS; status per sel ada di `docs/matriks-kemampuan.md`. Alur di bawah menggambarkan rancangan produk (plan D-14, WS-16, WS-53), bukan hasil yang sudah terbukti.

**Status implementasi:** inti (`src/tailscale.rs`, `src/netdiag.rs`, `src/routes.rs`), perintah desktop, dan panel UI (pairing kode 6 digit, bagian Tailscale di panel koneksi, tombol diagnosis) sudah ada dan lulus tes otomatis di satu Mac. Status kode sel rute `tailscale` di `docs/matriks-kemampuan.md`: macOS `aplikasi-terkompilasi`, Windows dan Linux `adaptor-terkompilasi`; status gerbang semua `menunggu-gerbang`. Alur dua perangkat belum pernah dijalankan pada tailnet nyata. Kalimat dalam kala kini di bawah ("aplikasi menjalankan …") menjelaskan perilaku yang dirancang, bukan yang sudah terbukti.

## Yang dirancang dilakukan Tetituts

- **Pairing: kode 6 digit.** Dua perangkat dipasangkan dengan membandingkan kode 6 digit yang tampil di kedua layar (commit-reveal, D-08), bukan lagi menukar sertifikat atau fingerprint manual seperti alur v1. Jendela pemasangan hanya terbuka lewat aksi eksplisit ("Izinkan pemasangan (60 detik)", WS-50), tidak diperpanjang otomatis, dan menutup setelah 3 percobaan gagal. Pairing Tetituts tetap wajib di atas Tailscale.
- **Alamat.** Tiga cara memberi alamat tujuan: (1) alamat manual: IP tailnet atau nama MagicDNS dengan port (bawaan `24832`, `desktop/src/profile.rs:16`; tanpa port dipakai port bawaan; IPv6 boleh tanpa kurung, aturan masukan di `RouteTarget::parse_input`, `src/routes.rs:326`); (2) bagian Tailscale di panel koneksi (WS-53): status klien, IP dan nama MagicDNS perangkat sendiri, daftar peer tailnet online; (3) pencarian peer tailnet ("Cari di Tailscale") yang hanya berjalan atas permintaan pengguna (D-14). Peer yang sudah dipasangkan mengingat alamat terakhir yang berhasil.
- **Deteksi Tailscale.** Aplikasi menjalankan CLI `tailscale status --json` dengan batas waktu 2 detik (`src/tailscale.rs:42,468`; lokasi CLI: `locate_cli`, `src/tailscale.rs:371`; keluaran dibatasi `src/tailscale.rs:44`). Tidak memakai LocalAPI Tailscale (D-14). Yang terbaca: status klien (berjalan atau tidak), IP dan nama MagicDNS diri, dan peer online dengan IP Tailscale. Keterbatasan kontrak: antarmuka status hanya membawa state dan alamat, jadi "belum masuk" tidak dibedakan dari "mati" di UI (papan, KENDALA WS-16).
- **Penemuan mDNS tidak dipakai di tailnet.** Alamat Tailscale (`100.64.0.0/10`, `fd7a:115c:a1e0::/48`) dikecualikan dari iklan mDNS (`src/discovery.rs:280,302`); jalur ini memakai alamat yang dimasukkan atau hasil pencarian Tailscale. Urutan coba alamat per perangkat: LAN, manual, Tailscale, lalu Bluetooth (D-14).
- **Diagnostik rute.** Bila sambungan gagal, aplikasi dirancang menjalankan diagnosis bertahap nama, TCP, TLS (perintah `diagnose`, `desktop/src/cmd_net.rs:60`, meneruskan `EngineCommand::Diagnose` ke engine) dan menampilkan kode serta saran dari `src/netdiag.rs:32` (`DiagCode`): nama gagal diurai (`NameNotResolved`/`NoAddresses`), habis waktu (`Timeout`), ditolak (`Refused`), tidak ada rute (`Unreachable`), diblokir kebijakan lokal (`PermissionDenied`), jabat tangan gagal (`HandshakeFailed`), identitas tak dipercaya atau belum dipasangkan (`UntrustedPeer`). Batas waktu bawaan 3 detik untuk urai nama dan 3 detik untuk sambung (`src/netdiag.rs:79-84`). Pesan tidak menyimpulkan satu penyebab bila tidak pasti.
- **Direct vs relay.** Tailscale memilih jalur langsung atau relay. Tetituts menggolongkan rute `tailscale` sebagai lambat kecuali ada petunjuk jalur langsung dari `tailscale status` (`CurAddr` terisi = direct; hanya `Relay` terisi atau tidak diketahui = lambat; `src/tailscale.rs:272-276`, `src/routes.rs:397-411`). Rute lambat memakai parameter lebih longgar: masa lease 1500 ms, heartbeat 400 ms, tenggat grant 1500 ms (`src/proto.rs:1105-1109`), potongan data 2 KiB (`src/proto.rs:38`), buffer kirim 8 KiB (`src/link.rs:221`), dan batas satu berkas 5 MiB (`src/proto.rs:1077`) dengan tawaran pindah ke jalur lain bila tersedia. Konsekuensi yang diperkirakan: clipboard dan file lewat relay lebih lambat, dan lease hanya bertahan bila RTT di bawah separuh masa lease (< 750 ms). Angka akhir diukur di GF-TS dan GF-PERF; sebelum itu semua angka adalah parameter rancangan, bukan hasil ukur.

## Menyiapkan tailnet

1. Pastikan klien Tailscale aktif dan kedua PC masuk tailnet yang sama (`tailscale ip -4` mengembalikan alamat). Masuk tailnet adalah langkah manusia (H-5).
2. Pastikan tailnet dan kebijakannya mengizinkan TCP dari perangkat pengendali ke perangkat tujuan pada port Tetituts. Jika kebijakan memakai grants, berikan selektor port sempit (mis. `tcp:24832` untuk port bawaan), bukan semua port. Firewall OS tujuan juga harus mengizinkan TCP masuk pada port itu. Grants dan firewall lokal adalah kontrol terpisah; keduanya harus sesuai.
3. Port aplikasi bawaan `24832`; bila diubah di pengaturan, pakai port itu di grants, firewall, dan alamat yang dimasukkan. Pengaturan "terima koneksi" harus aktif di tujuan.
4. Alamat bind listener pada v2 tidak ditetapkan di plan; kode sesi lama masih di `desktop/src/peer.rs`. Menunggu WS-30/WS-40: jangan mengandalkan asumsi bind hanya ke LAN atau loopback. Periksa bahwa listener terjangkau lewat IP tailnet (mis. `lsof -nP -iTCP:24832 -sTCP:LISTEN` di macOS/Linux, `Get-NetTCPConnection -LocalPort 24832` di Windows) dan catat hasilnya di lembar GF-TS.

Rujukan: [MagicDNS](https://tailscale.com/docs/features/magicdns), [grants explained](https://tailscale.com/docs/features/access-control/grants/grants-explained), [sintaks grants](https://tailscale.com/docs/reference/syntax/grants), [jenis koneksi](https://tailscale.com/docs/reference/connection-types).

## Alur penggunaan yang dirancang

1. Di tiap PC: Tailscale aktif, Tetituts berjalan, terima koneksi aktif.
2. Di PC tujuan: buka jendela pemasangan lewat aksi eksplisit (60 detik).
3. Di PC pengendali: buka panel koneksi, pilih peer dari bagian Tailscale atau masukkan IP tailnet/nama MagicDNS dengan port. Untuk memisahkan masalah nama dari konektivitas, coba IP numerik lebih dulu, baru nama MagicDNS.
4. Cocokkan kode 6 digit di kedua layar lalu setujui di kedua sisi. Peer tersimpan dan dapat dihubungkan lagi tanpa pairing ulang.
5. Pindahkan fokus ke tujuan di area uji dan periksa input. Gunakan hanya area uji yang tidak berisi pekerjaan penting; jangan menguji dengan mengetik ke dokumen pribadi.
6. Untuk mengetahui jalur Tailscale, jalankan `tailscale ping <IP-atau-nama>` dan `tailscale status`; catat `direct`, `relay` (DERP), atau `peer-relay`. `tailscale ping` menguji antar-daemon Tailscale, bukan ICMP OS dan bukan uji port aplikasi.

## Membaca kegagalan

- Nama tidak diurai (`NameNotResolved`): periksa ejaan, status Tailscale, dan MagicDNS. Coba IP tailnet untuk memisahkan nama dari konektivitas.
- `tailscale ping` berhasil tetapi koneksi aplikasi gagal: daemon dapat menjangkau peer, tetapi port listener belum terbukti tersedia. Periksa aplikasi tujuan berjalan, port, bind, grants, dan firewall OS.
- `tailscale ping` gagal: konektivitas Tailscale belum terbukti; periksa status kedua perangkat dan kebijakan tailnet. Kegagalan ini sendiri tidak menunjuk satu penyebab.
- `Refused` (ditolak) biasanya berarti tidak ada listener pada alamat/port itu atau ditolak aktif; `Timeout` dapat berarti paket difilter, jalur tak tersedia, atau listener tidak menjawab. Jangan menyimpulkan penyebab tunggal hanya dari pesan ini; kombinasikan dengan `tailscale ping` dan cek grants/firewall.
- TCP tersambung tetapi gagal di TLS atau pairing (`HandshakeFailed`, `UntrustedPeer`): jaringan dan listener sudah tercapai; periksa pairing, versi aplikasi di kedua sisi (build lama dan baru saling menolak di jabat tangan), dan kepercayaan perangkat.

## Batas bukti dan rujukan

- Prosedur uji dua perangkat dengan kriteria lulus terukur: `docs/gerbang/GF-TS.md` (MagicDNS, IP tailnet, direct, relay, port ditolak, pengukuran parameter lease rute lambat). Jangan menandai rute Tailscale terverifikasi sebelum lembar hasil GF-TS terisi dari uji nyata.
- Uji lokal (L-13) hanya penguraian, pemilihan alamat, dan bind; tidak menggantikan GF-TS.
- Pengukuran latensi dan pelepasan: `docs/gerbang/GF-PERF.md`.
