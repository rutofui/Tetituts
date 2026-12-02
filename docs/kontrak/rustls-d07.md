# API rustls untuk D-07 (WS-04 sub-tugas 6, A-5)

Versi: rustls 0.23.46 (Cargo.lock), fitur `std` + `ring`, TLS 1.3 saja (seperti `src/transport.rs`).
Bukti awal (modul `d07` di tes kontrak, kini dihapus): 12 tes di memori lewat `duplex_pair`; perilaku produksinya diuji di `src/transport`.
Kesimpulan A-5: SEMUA API yang dibutuhkan ada dan bekerja; D-07 dapat dijalankan, dengan penyesuaian
di bagian "Tinjauan".

## API persis dan apa yang terbukti

| Kebutuhan | API | Bukti (tes) |
|---|---|---|
| Pilih konfigurasi per ALPN | `rustls::server::Acceptor::default()`, `read_tls`, `accept() -> Result<Option<Accepted>, (Error, AcceptedAlert)>`, `Accepted::client_hello().alpn()`, `Accepted::into_connection(Arc<ServerConfig>) -> Result<ServerConnection, (Error, AcceptedAlert)>`, `AcceptedAlert::write_all` | `acceptor_memilih_konfigurasi_menurut_alpn`: control/2, data/1, pair/1 masing-masing ke `ServerConfig` sendiri (`alpn_protocols` satu nilai; salah pilih = jabat tangan gagal) |
| ALPN tak dikenal (DITAWARKAN klien) | pakai konfigurasi terketat (control); rustls menolak karena `alpn_protocols` server tidak kosong dan tidak ada yang cocok (`hs.rs`, cabang `if let Some(their_protocols)`) | `alpn_tak_dikenal_ditolak_dengan_alert`: server `Error::NoApplicationProtocol`, klien `AlertReceived(NoApplicationProtocol)` |
| ALPN ABSEN (ClientHello tanpa ekstensi ALPN) | rustls (TLS, bukan QUIC) TIDAK menolak: jabat tangan lanjut dengan `alpn_protocol() == None`. Pemilih `Acceptor` WAJIB menolak eksplisit: `accepted.client_hello().alpn()` bernilai `None` -> tulis alert fatal `no_application_protocol` (rekaman polos `15 03 03 00 02 02 78`; API rustls 0.23.46 tidak punya penulis alert tanpa jalur galat, `send_fatal_alert` privat dan `AcceptedAlert` hanya lahir dari galat) lalu tutup, JANGAN `into_connection`. Pengaman berlapis: setelah jabat tangan `alpn_protocol()` wajib `Some` dan sama dengan konfigurasi terpilih | `tanpa_alpn_ditolak` (klien `alpn_protocols = vec![]`): tidak ada `ServerConnection`, klien `AlertReceived(NoApplicationProtocol)`; `Run::established()` mensyaratkan `alpn_protocol().is_some()` di semua tes lulus |
| Bukan TLS | `accept()` memberi `AcceptedAlert` | `bukan_tls_ditolak_acceptor_dengan_alert` (alert tertulis) |
| Verifier tolak-semua / trust-store | implementasi sendiri `rustls::server::danger::ClientCertVerifier` (`root_hint_subjects` = `&[]`, `verify_client_cert` cocokkan DER persis di store hidup, `verify_tls1{2,3}_signature` didelegasikan ke `rustls::crypto::verify_tls1{2,3}_signature` dengan `provider.signature_verification_algorithms`, `supported_verify_schemes`), dipasang lewat `ServerConfig::builder_with_protocol_versions(..).with_client_cert_verifier(Arc<dyn ClientCertVerifier>)`. Galat: `Error::InvalidCertificate(CertificateError::UnknownIssuer)` | `tak_dikenal_menerima_unknown_ca_di_control_dan_data`, `trust_store_kosong_menerima_unknown_ca` |
| Alert `unknown_ca` terlihat klien | rustls memetakan `UnknownIssuer` ke `AlertDescription::UnknownCA`; klien melihat `rustls::Error::AlertReceived(AlertDescription::UnknownCA)` dari `process_new_packets` (sebagai `io::Error` `InvalidData` dengan galat rustls di `get_ref()` bila lewat `read_tls`/`complete_io`) | kedua tes di atas: `client_err == Some(AlertReceived(UnknownCA))`, server `InvalidCertificate(UnknownIssuer)` |
| Trust store kosong tanpa akar kosong (F-12) | `WebPkiClientVerifier::builder(Arc<empty RootCertStore>).build()` memang `Err` | dibuktikan di `trust_store_kosong_...`; verifier kustom tidak membangun akar sama sekali, jadi peer yang dulu dikenal pun ditolak setelah store dikosongkan |
| Pencabutan seketika (butir 3) | store dibaca per jabat tangan (`Arc<Mutex<Vec<CertificateDer>>>`); setelah jabat tangan `ServerConnection::peer_certificates()[0]` dicocokkan lagi | `pencabutan_langsung_dengan_resumption_mati`, `acceptor_memilih...` |
| Resumption mati | klien: `ClientConfig.resumption = rustls::client::Resumption::disabled()`; server: `session_storage = Arc::new(rustls::server::NoServerSessionStorage {})` dan `send_tls13_tickets = 0` (nama bidang BUKAN `send_tickets`); `ticketer` bawaan tidak menghasilkan tiket | `resumption_mati_di_klien_dan_server`: tiga jabat tangan berturut dengan konfigurasi yang sama, `handshake_kind() == Some(HandshakeKind::Full)` di kedua ujung, untuk (klien mati, server mati), (klien mati, server hidup), (klien hidup, server mati) |
| Kontrol negatif resumption | bawaan rustls | `kontrol_resumption_menyala_menembus_pencabutan`: dengan resumption hidup jabat tangan kedua `Resumed` MESKIPUN peer sudah dicabut dari store (verifier klien tidak dipanggil ulang). Ini alasan butir 2 D-07 wajib |
| `pair/1`: tak dikenal hanya saat jendela terbuka; 1 sertifikat; <= `MAX_CERTIFICATE_BYTES` | `ClientCertVerifier` kedua (`PairVerifier`) membaca `AtomicBool` jendela per jabat tangan; `intermediates` kosong; `end_entity.len()` | `pair_menerima_tak_dikenal_hanya_saat_jendela_terbuka` (tertutup: `unknown_ca`; terbuka: lolos; ditutup lagi: `unknown_ca`), `pair_menolak_rantai_dan_sertifikat_terlalu_besar` (server `InvalidCertificate(BadEncoding)`, klien `AlertReceived(BadCertificate)`) |
| Pemrakarsa `pair/1` menerima server tak dikenal | `ClientConfig::builder_with_protocol_versions(..).dangerous().with_custom_certificate_verifier(Arc<dyn ServerCertVerifier>)` | `pair_kontak_pertama_kedua_sisi_tak_saling_kenal_dan_exporter_sama`: exporter `EXPORTER-Tetituts-Pair-v1` (32 byte) identik di kedua ujung, sertifikat lawan benar di kedua ujung |

## Keterbatasan (tidak terbukti oleh tes ini)

- Semua di atas lewat `MemDuplex`. Di TCP nyata server yang menutup soket segera setelah menulis alert
  dapat menyebabkan RST dan klien kehilangan alert sebelum membacanya. Server harus: tulis alert sampai tuntas
  (`wants_write()` false), `shutdown(Write)`, lalu kuras/baca sebentar dengan tenggat, baru `close`. Perlu tes TCP
  loopback di WS-10/WS-12 sebelum D-08 bergantung pada `unknown_ca`.
- TLS 1.3: klien memandang jabat tangan SELESAI sebelum server memverifikasi sertifikat kliennya; penolakan
  tiba sebagai alert pada bacaan pertama sesudahnya (dalam tes: tiba saat `pump` berikutnya). Pembukaan
  yang sukses bukan bukti diterima. Kode penghubung harus membaca (setidaknya satu putaran) sebelum
  menganggap sambungan kendali sah, dan memetakan `AlertReceived(UnknownCA)` itu ke "ditolak".
  (Sifat TLS 1.3; tes menegaskan hasil akhir, bukan urutan.)
- `pump_tls` (testkit) tidak menulis alert setelah galat; pembantu `pump` di tes menulisnya. `transport.rs`
  (`complete_io`) menulis alert secara otomatis, tetapi jalur non-blocking (mux) harus melakukannya sendiri.
- Verifier tidak menguji masa berlaku sertifikat (identik dengan perilaku sekarang: pin DER persis).
  `rustls::crypto::ring::default_provider()` dipakai eksplisit untuk algoritma tanda tangan; `transport.rs`
  memakai penyedia bawaan lewat fitur crate (sama: ring).
- Batas ukuran sertifikat di `pair/1` dicek oleh verifier SETELAH rustls menyangga pesan `Certificate`;
  rustls sendiri membatasi pesan handshake sekitar 64 KiB, jadi memori terbatas; pesan lebih besar ditolak rustls
  sebelum verifier (galat rustls, bukan `BadEncoding`).

## Tinjauan terhadap D-07

Dapat dijalankan apa adanya untuk butir (1), (2), (3), (4). Catatan/usulan (plan tidak diubah):

0. **ALPN absen tidak ditolak rustls (koreksi m-3).** Klaim "ALPN tak dikenal -> rustls sendiri menolak" hanya benar
   bila klien MENAWARKAN ALPN lain (`hs.rs:96-120`: penolakan `NoApplicationProtocol` ada di dalam
   `if let Some(their_protocols) = &hello.protocols` dan hanya bila `our_protocols` tidak kosong; pemeriksaan ketat
   untuk ALPN absen hanya di cabang `is_quic()`, baris 122-135). ClientHello tanpa ekstensi ALPN tersambung dengan
   `alpn_protocol() == None`. WS-10 WAJIB: (i) di pemilih `Acceptor`, `client_hello().alpn() == None` ->
   alert `no_application_protocol` + tutup, tanpa `into_connection`; (ii) setelah jabat tangan, `alpn_protocol()`
   harus `Some` dan sama dengan konfigurasi yang dipilih (seperti `Channel::from_protocol`). Jangan mengandalkan
   rustls untuk (i).

1. **Sisi pemrakarsa `pair/1` tidak disebut di D-07.** Pemrakarsa belum memegang sertifikat penjawab, jadi
   `with_root_certificates` tidak dapat dipakai; perlu `ServerCertVerifier` kustom (`dangerous()`),
   yang menerima satu sertifikat <= batas ukuran dan tetap memverifikasi tanda tangan CertificateVerify.
   Usul: tambahkan kalimat ini ke D-07 butir (4) dan catat bahwa `Credentials::connect` (verifier akar tunggal)
   tidak dipakai di jalur pairing.
2. **Butir (2) dapat dibuktikan perlu**: tanpa mematikan resumption, pencabutan tidak berlaku pada sesi lanjutan
   (tes kontrol). Disarankan mematikan di KEDUA sisi (cukup salah satu untuk hasil `Full`, tetapi sisi lawan
   tak terkendali); `handshake_kind()` dapat dipakai sebagai pernyataan di tes WS-10.
3. **Butir (3)**: dengan verifier kustom yang membaca store hidup per jabat tangan, pin DER sudah ditegakkan DI DALAM
   jabat tangan. Pencocokan ulang pasca-jabat-tangan tetap berguna sebagai pertahanan berlapis dan untuk
   mengambil `DeviceId`, tetapi bukan satu-satunya penjaga. Usul: nyatakan keduanya.
4. **Alert untuk butir (4)** adalah `bad_certificate` (bukan `unknown_ca`); pemrakarsa tidak dapat membedakannya dari
   gangguan lain, yang wajar (hanya peer berniat buruk yang mengirim rantai/ukuran salah).
5. **Jendela dicek di verifier (per jabat tangan)**, bukan hanya saat memilih konfigurasi: menutup race antara
   `ClientHello` dan `Certificate`. Pembebanan percobaan atomik D-08 tetap di `Commit`; jendela yang ditutup oleh
   percobaan ketiga membuat sambungan `pair/1` baru ditolak dengan `unknown_ca`.
6. Nama bidang: `send_tls13_tickets`; `Resumption::disabled()`; `NoServerSessionStorage`. Perlu dicatat di WS-10 agar tidak salah ketik.

## Tinjauan terhadap D-08

- Protokol (commit-reveal di atas `pair/1`) memakai exporter `EXPORTER-Tetituts-Pair-v1`: terbukti identik di
  kedua ujung pada kontak pertama dua sisi yang tidak saling kenal (`pair_kontak_pertama_...`), tanpa
  `ClientHello` resumption.
- Aturan "koneksi kendali ditolak dengan `unknown_ca` -> hapus entri menunggu" dapat dijalankan: sinyalnya
  `Error::AlertReceived(AlertDescription::UnknownCA)`, dan terbukti hanya muncul untuk sertifikat tak dikenal
  atau trust store kosong (butir 4 menghasilkan `BadCertificate`, ALPN salah `NoApplicationProtocol`, jadi tidak
  tercampur). Syarat tambahan: lihat keterbatasan TLS 1.3 dan RST di atas; tanpa membaca setelah jabat tangan,
  pemrakarsa tidak akan melihat alert itu. Alert dikirim peer yang terotentikasi (terenkripsi), bukan pihak di jaringan,
  jadi pihak ketiga tidak bisa memicu penghapusan entri; peer itu sendiri bisa, dan itu dapat diterima (entri hanya untuk peer itu).
- Tidak ada perubahan D-08 yang diperlukan dari bukti ini. Risiko yang tersisa ada di jalur TCP (alert hilang karena RST),
  yang harus diuji WS-10/WS-12.
