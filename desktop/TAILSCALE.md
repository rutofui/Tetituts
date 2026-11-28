# Menguji koneksi Tetituts melalui Tailscale

Panduan ini menjelaskan jalur IP Tailscale untuk dua PC. Tailscale menyediakan konektivitas IP pada sistem operasi; Tetituts tetap memakai listener TCP/TLS dan pairing perangkatnya sendiri. Tailscale tidak menggantikan pairing atau persetujuan kendali.

## Alamat dan akses

Pastikan Tailscale aktif dan kedua PC terhubung ke tailnet yang mengizinkan koneksi di antara keduanya. Gunakan alamat IP tailnet tujuan, atau nama MagicDNS jika MagicDNS aktif dan nama dapat di-resolve. MagicDNS memberi nama DNS pada perangkat tailnet; IP tailnet dapat dipakai sebagai alternatif. Alamat ini bukan alamat mDNS `.local` Tetituts.

Penerima harus mendengarkan pada **alamat IP tailnet miliknya secara eksplisit**, pada port aplikasi yang sama dengan yang dipakai pengirim. Port bawaan desktop saat ini `24832`; bila listener dikonfigurasi pada port lain, gunakan port itu. Jangan mengandalkan bind hanya ke alamat LAN atau loopback. Jangan aktifkan advertise mDNS untuk sesi Tailscale: penemuan mDNS bergantung pada multicast lokal dan tidak diperlukan ketika alamat IP/MagicDNS dimasukkan.

Izin tailnet harus mengizinkan TCP dari perangkat pengendali ke perangkat penerima pada port listener tersebut. Jika kebijakan memakai grants, berikan sumber dan tujuan yang sesuai dengan selektor port sempit, misalnya `tcp:24832`, bukan akses semua port. Firewall sistem operasi penerima juga harus mengizinkan TCP masuk pada alamat/interface dan port itu. Tailscale grants dan firewall lokal adalah kontrol terpisah; keduanya perlu sesuai.

Rujukan: [MagicDNS](https://tailscale.com/docs/features/magicdns), [grants explained](https://tailscale.com/docs/features/access-control/grants/grants-explained), [sintaks grants](https://tailscale.com/docs/reference/syntax/grants).

## Uji dua perangkat

1. Pada kedua PC, pastikan klien Tailscale aktif. Buka **Identitas perangkat** pada kedua PC. Tukarkan sertifikat publik dan fingerprint SHA-256 penuh melalui kanal yang dipercaya. Bandingkan fingerprint secara independen (64 digit hex) pada kedua sisi sebelum meneruskan; jangan menerima fingerprint yang hanya dikirim bersama sertifikat tanpa verifikasi.
2. Pada penerima, masukkan sertifikat publik dan fingerprint pengendali ke kolom pairing, lalu pilih **Terima kendali**. Pairing ini berlaku untuk sesi saat ini. Siapkan area uji yang tidak berisi pekerjaan penting, batasi fokus ke aplikasi uji yang terlihat, dan berikan izin kendali eksplisit pada penerima. Jangan menguji dengan mengetik ke aplikasi atau dokumen pribadi.
3. Pada penerima, mulai mode menunggu koneksi dan bind ke IP tailnet penerima pada port yang disepakati (bawaan `24832`). Matikan advertise mDNS. Jika memakai IPv6, tulis alamat literal dalam kurung siku sebelum port, misalnya `[alamat-ipv6]:24832`.
4. Pada pengendali, masukkan sertifikat publik dan fingerprint penerima yang sudah diverifikasi. Isi tujuan dengan IP numerik dan port, misalnya `100.x.y.z:24832` atau `[alamat-ipv6]:24832`, lalu pilih **Hubungkan**. Untuk mengisolasi resolusi nama dari koneksi, jalankan uji pertama dengan IP numerik. Uji berikutnya boleh memakai nama MagicDNS dalam bentuk `nama-perangkat:24832` jika UI menerima nama host.
5. Setelah sesi tersambung, gunakan hanya aksi uji input yang disediakan aplikasi di area fokus uji, lalu hentikan sesi dan cabut izin. Aplikasi saat ini mendukung satu peer per sesi; prosedur ini tidak membuktikan fitur clipboard native atau transfer file.
6. Untuk mendiagnosis jalur Tailscale, jalankan `tailscale ping <IP-tailnet-atau-nama>` dan `tailscale status`. `tailscale ping` menguji komunikasi antar-daemon Tailscale dan melaporkan jalur yang dicoba; itu bukan ping ICMP OS dan bukan uji port TCP aplikasi. Status/keterangan ping dapat menunjukkan `direct`, `relay` (DERP), atau `peer-relay`. Koneksi relay tetap konektivitas yang valid; catat jenis jalurnya bersama hasil uji aplikasi.
7. Ulangi dari pengendali ke penerima setelah menutup sesi dan mulai sesi baru, dengan pairing sesi baru pada kedua sisi. Catat OS, alamat/port yang dipakai, apakah DNS berhasil, hasil koneksi dan input aplikasi, hasil verifikasi/pairing, serta jalur direct/relay yang dilaporkan. Jangan simpan sertifikat privat atau data sensitif dalam laporan.

Rujukan diagnostik: [jenis koneksi](https://tailscale.com/docs/reference/connection-types), [troubleshooting TCP antarperangkat](https://tailscale.com/docs/reference/troubleshooting/network-configuration/tcp-connection-two-devices).

## Membaca kegagalan

- Nama tidak ter-resolve: periksa ejaan, status Tailscale dan MagicDNS/DNS perangkat. Coba IP tailnet untuk memisahkan masalah nama dari konektivitas.
- `tailscale ping` berhasil tetapi koneksi aplikasi gagal: daemon Tailscale dapat menjangkau peer, tetapi ini belum membuktikan port listener tersedia. Periksa bind penerima, port, grants, dan firewall OS.
- `tailscale ping` gagal: konektivitas Tailscale belum terbukti. Periksa status kedua perangkat, tailnet dan kebijakannya; kegagalan ini sendiri tidak mengidentifikasi penyebab tunggal.
- Penolakan koneksi TCP biasanya berarti tujuan menolak koneksi atau tidak ada listener yang menerima pada alamat/port tersebut; periksa juga firewall. Timeout dapat terjadi karena paket difilter, jalur tidak tersedia, listener tidak menjawab, atau sebab lain. Jangan menyimpulkan penyebab tunggal hanya dari pesan ini.
- TCP tersambung tetapi pairing/autentikasi Tetituts gagal: jaringan dan listener sudah dicapai; periksa persetujuan, fingerprint, serta kredensial/protokol aplikasi.

## Batas bukti saat ini

Ini adalah prosedur berbasis dokumentasi Tailscale dan konfigurasi sumber yang tersedia. Belum ada bukti uji aplikasi Tetituts melalui dua perangkat di tailnet, pada jalur direct atau relay, maupun pengujian port ditolak. Status Tailscale lokal yang dicatat di rencana proyek tidak membuktikan koneksi antarperangkat. Jangan menandai uji N04 lulus sampai hasil aktual dua perangkat dicatat.
