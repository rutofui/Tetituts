# Pola bangun mux (WS-04 sub-tugas 1, catatan untuk WS-12)

Purwarupa: `tests/contract_slice.rs`, modul `purwarupa` (sekitar 400 baris). Tes perilaku:
modul `tes_mux`, dijalankan lewat `MuxUnderTest` + konstanta `SPAWN`. WS-12 mengganti isi
`SPAWN` (dan menulis adaptor `MuxUnderTest` untuk `MuxHandle` + `Receiver<Inbound>`), lalu
menghapus modul `purwarupa`; tes tidak perlu diubah. `send_msg` pada trait memilih `Msg`
atau `Part` menurut ukuran (di `Mux` nyata itu tugas enkoder; `Message::priority()` memilih kelas).

## Bentuk loop

- Satu `mio::Poll`, satu `Arc<mio::Waker>` (token `WAKE`), satu thread.
- `MuxHandle::send_*`: `mpsc::Sender::send` lalu `waker.wake()`.
- `NbIo::Generic`: `io.set_waker(Arc::new(move || { let _ = w.wake(); }))` memakai Waker yang sama.
  Klosur hanya memanggil `wake()`; `MemDuplex` memanggilnya dari thread mana pun (termasuk thread pewaktu)
  di luar kunci internalnya, jadi tidak ada risiko kebuntuan.
- Putaran: (1) `try_recv` sampai kosong; (2) `service()`; (3) `poll(&mut events, None)`.
  Timeout `None` kecuali saat menutup (tenggat 2 detik agar `close` tidak menggantung bila lawan berhenti membaca).
  Tidak ada tidur/spin: tes `idle_tidak_polling_sibuk` mengukur <= 5 putaran per sisi dalam 400 ms idle
  (ambang `IDLE_MAX_ROUNDS = 5`; terukur 3 kali: selisih idle 0 di kedua sisi. Ambang 5 meloloskan beberapa bangun
  palsu pada mesin sibuk, tetapi menangkap polling sekecil `poll(10 ms)` (~40 putaran) apalagi polling sibuk).
  Bila `loop_iterations` tidak tersedia tes PANIK (bukan lulus kosong): WS-12 WAJIB mengekspos penghitung putaran
  loop `Mux` untuk tes (fitur `dev-hooks` atau `cfg(test)`) dan menyambungkannya di adaptor `MuxUnderTest`.
- `service()` mengulang sampai tidak ada kemajuan: isi plaintext TLS hanya saat `!tls.wants_write()`,
  `pump_tls` (tulis TLS keluar sampai `WouldBlock`, baca TLS masuk), baca plaintext, pecah frame.

## Registrasi minat dan kapan waker dipanggil

- `NbIo::Generic` tidak punya fd, jadi TIDAK ada `registry().register`; kesiapan hanya lewat Waker.
  Akibatnya tiap bangun harus mencoba baca DAN tulis (tidak ada event per-arah). Ini murah karena
  keduanya `WouldBlock`.
- `DuplexIo` (testkit) memanggil waker saat data tiba, saat ruang tulis kembali setelah `WouldBlock`
  penuh, dan saat putus/tutup. Konsekuensi untuk mux: SELALU tulis sampai `WouldBlock` (atau sampai
  tak ada yang dikirim). Berhenti menulis sebelum `WouldBlock` berarti tidak akan ada waker untuk melanjutkan.
- Jalur TCP (`NbIo::Tcp`, belum diprototipekan, ditandai `Unsupported` di purwarupa): daftarkan
  `Interest::READABLE` terus-menerus dan tambahkan `WRITABLE` hanya saat `tls.wants_write()` setelah
  `WouldBlock` (daftar ulang dengan `reregister`); Token berbeda dari `WAKE`.
- Waker mio tidak hilang bila dipicu sebelum `poll` (event menunggu dibaca), maka urutan "kosongkan antrean,
  layani, poll" aman: perintah yang tiba di antara `try_recv` dan `poll` sudah memicu Waker. Terbukti
  oleh tes banyak pengirim serentak (400 pesan dari 4 thread + arah balik) tanpa tenggat.
- Layani sekali sebelum `poll` pertama: data yang sudah ada sebelum `set_waker` dipasang tidak akan
  memicu waker (di purwarupa dijamin karena putaran pertama langsung `service()`).

## Jebakan yang ditemukan

1. `testkit::net::pump_tls` kembali segera saat `process_new_packets` gagal dan TIDAK menulis alert
   TLS yang antre. Pemanggil harus `write_tls` sampai `wants_write()` false sebelum menutup
   (purwarupa melakukannya di `flush_best_effort`). Sama untuk mux nyata: kirim alert, baru tutup.
   (Dipakai juga oleh bukti `unknown_ca` di `rustls-d07.md`.)
2. `pump_tls` memetakan EOF TCP tanpa `close_notify` ke `UnexpectedEof`, sedangkan `close_notify` bersih
   muncul sebagai `reader().read() == Ok(0)` (dan `wants_read()` menjadi false). Bedakan keduanya untuk
   `Inbound::Closed(kind)`; purwarupa memakai `ConnectionAborted` untuk penutupan bersih. WS-12 perlu
   menetapkan konvensi (mis. bersih = `ConnectionAborted`, tanpa notify = `UnexpectedEof`).
3. Plaintext TLS dapat tiba bersamaan dengan EOF/galat: baca plaintext SEBELUM melaporkan galat `pump_tls`.
4. Jangan menumpuk antrean bayangan di dalam rustls: `writer().write_all` menyangga sampai 64 KiB
   (`buffer_limit`). Memasukkan hanya saat `!wants_write()` menjaga D-04 (satu `Part` di depan) dan
   membuat frame tinggi menyalip pesan besar (tes `prioritas_tinggi_menyalip_part_di_tautan_lambat`:
   Ping tiba sebelum ClipData 120 KB pada 200 KiB/detik).
5. `close()` di purwarupa membuang antrean keluar yang belum diserahkan ke TLS; `Drop` handle juga menutup.
   WS-12 harus memutuskan semantik (flush dulu atau buang) dan mendokumentasikannya.
6. Saluran masuk purwarupa tak terbatas (`mpsc::channel`). Mux nyata memakai antrean terbatas dan
   berhenti membaca (backpressure TCP) saat penuh, jangan membuang frame.
7. Format kawat purwarupa hanya untuk uji: `u32 BE panjang | tag (FrameTag) | isi`; Frame lewat
   `Frame::encode` (tag sudah di byte pertama), Msg lewat `encode_msg_frame`, Part lewat `PartWriter` (4 KiB)
   dan `PartReader` (satu per koneksi). `PartReader` menolak galat sebagai pelanggaran protokol; mux menutup koneksi.
8. Tes mengandalkan `nb_connection_pair`: ia sudah menguras tiket sesi pasca jabat tangan, jadi pipa bersih
   saat mux mengambil alih. Mux nyata dari `Connection::into_nonblocking` harus menguras sisa plaintext/TLS
   yang sudah tersangga di `Connection` sebelum diserahkan.

## Cakupan tes perilaku (harus tetap lulus dengan `Mux` nyata)

`frame_msg_dan_part_dua_arah`, `banyak_pengirim_serentak_urutan_per_pengirim`,
`pipa_kecil_backpressure_dua_arah` (MTU 512, kapasitas 4 KiB, pesan 110 dan 120 KB serentak),
`prioritas_tinggi_menyalip_part_di_tautan_lambat`, `idle_tidak_polling_sibuk` (WAJIB:
`loop_iterations()` harus `Some`, jika tidak tes panik), `tutup_bersih_melepas_token_umur` (`ControlBinding::is_alive()` false di kedua sisi).
Belum tercakup (WS-12 sub-tugas 10): TCP loopback nyata, jitter/putus acak, penggabungan `Motion`, `Overflow`/`Backpressure`.
