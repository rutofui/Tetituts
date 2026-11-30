# Kait dengan konteks (WS-04 sub-tugas 3, K-4)

Bukti: `tests/contract_slice.rs`, modul `kait` (13 tes; putaran R-1 menambah arah D-13 yang sebenarnya, validasi
kepemilikan tawaran, dan sambung ulang; putaran Q-1 menambah dua pengendali, arah masuk di klien TLS, varian
`dial_early` tenggat I/O, dan TTL parkir). Hasil: **tidak ada tambahan pada `HookCtx`/`HookHost`/
`DataDialer`/`JobTx`**; yang berubah hanya dok semantik `HookCtx::data_dialer` (dipertegas, lihat butir 1). Ada satu celah di `transport.rs` (lihat "Temuan").

## Yang dibangun di tes

- Dua engine tiruan (satu thread tiap engine): kanal masuk `Inbox` (perintah, pesan peer, koneksi data, bangun)
  dengan `recv_timeout(20 ms)` sebagai tick; `JobTx::new(tx, wake)` dengan `wake` = kirim `Inbox::Wake`;
  `MockHost: HookHost`; satu `FileHooks: SharingHooks` dipakai kedua sisi. Tiap putaran loop memancarkan
  `EngineEvent::Notice{code:"state"}` bercap waktu (pengganti event `State`).
- Koneksi kendali = `transport::Connection` TLS loopback NYATA. `control_binding(Arc::downgrade(&lifetime), 1)`
  diturunkan di kedua ujung; token umur (`Arc<()>`) hanya dipegang `MockHost` (peran mux). Pesan kendali
  (`Message`) lewat kanal dalam memori (mewakili mux; lewat `encode_msg_frame`/`decode_msg_frame`, jadi bentuk kawat
  dan batas bidang ikut diuji). Mux sendiri dibuktikan di bagian 1-2 berkas ini.
- Koneksi data = TLS loopback nyata. Pembuka = klien TLS koneksi kendali untuk peer itu (D-13; dua pengendali: sisi
  klien koneksi yang dipertahankan D-06), baik ia pengirim maupun penerima berkas. Predikat arah per peer =
  `cx.data_dialer(peer).is_some()` (helper `opens_data`), BUKAN `is_controller()`. `MockHost` mematuhi K-4: dialer
  `Some` JIKA DAN HANYA JIKA sisi itu klien TLS kendali untuk peer itu (D `controller=true` tetap tanpa dialer): `DataDialer::from_fn` berisi `TcpStream::connect` + `Credentials::connect(Channel::Data,
  HANDSHAKE_TIMEOUT = 2 s)` + `send_data_offer` + `bind_data_with(&binding)` + `set_io_timeout(kelas rute)`.
  Penerima koneksi (server TLS koneksi kendali untuk peer itu; bisa PENGIRIM atau PENERIMA berkas, dan boleh
  pengendali bila ada dua pengendali): pendengar menerima soket, pekerja per soket
  menjalankan jabat tangan (2 s) + `read_data_offer`, lalu `Inbox::Data{peer: conn.peer_device(), ..}` ->
  `on_data_connection(peer, offer, conn)`: validasi M-2 (bagian "Kewajiban pemanggil"), tandai terpakai, dan
  `bind_data_with(&cx.binding(peer), offer)` SEGERA di pekerja `cx.spawn` (tanpa menunggu jawaban), lalu
  `conn.set_io_timeout(kelas rute)` (cepat 30 s / lambat 120 s; 30 s bila `route_class` None).
- Peer ketiga B (tes M-2): identitas sendiri, `Credentials` B-D nyata (D memakai sertifikat/kunci yang sama),
  koneksi kendali B-D nyata, `ControlBinding` sendiri di MockHost D, pendengar data D khusus B yang memakai jalur
  pendengar yang sama.
- Berkas lewat `transfer_channel::send` / `receive` dan `Receiver` yang ada (`publish("received")`), isi dicek byte-persis.

## Alur yang terbukti

1. `on_command(SendFiles)` -> `cx.send(ClipOffer{Files{offer}})`; hashing berkas di pekerja `prepare`.
2. `on_job(Prepared)` (periksa ulang sesi) -> `cx.send(TransferOffer)`.
3. Penerima `on_message(TransferOffer)`: wajib cocok dengan `ClipOffer` yang pernah dilihat; `Receiver::begin`
   (disk) di pekerja; `on_job(ReceiverReady)` -> `cx.send(TransferAnswer{resume: receiver.position()})`.
4. Dua arah, dua bentuk (opener = klien TLS koneksi kendali untuk peer itu, D-13):
   - Pembuka PENGIRIM (C->D, arah umum): `on_message(TransferAnswer)` -> `cx.data_dialer(peer)` -> pekerja `dial`
     -> `on_job(Dialed)` -> pekerja `send` -> `on_job(Sent)`. Penerima koneksi (server TLS kendali) D: `on_data_connection` ->
     pekerja `bind` -> `on_job(Bound)` -> (jawaban sudah ada) pekerja `receive` + `publish` -> `on_job(Received)`;
     bila jawaban belum ada (`dial_early`) koneksi TERIKAT diparkir dan dilepas di `on_job(ReceiverReady)`.
   - Pembuka PENERIMA (D->C, arah D-13 yang sebenarnya): D (server TLS kendali) mengirim `TransferOffer`; C
     `Receiver::begin`, mengirim `TransferAnswer`, LALU men-dial (`DialedIn`) dan menerima. Koneksi data dapat tiba
     di pengirim D sebelum engine D memproses `TransferAnswer`: `on_data_connection` -> pekerja `bind` ->
     `on_job(Bound)`: (i) jawaban sudah ada -> `send`; (ii) belum -> `park` koneksi TERIKAT; `on_message(TransferAnswer)`
     melepas parkir `(offer, peer)` lalu `send`.
5. Setiap hasil job membawa `(offer, peer, generasi)`; kait memeriksa ulang `session_ok` =
   `cx.binding(peer)` ada, `is_alive()`, `generation()` sama, serta entri tawaran (dengan pemilik yang sama) masih
   ada, SEBELUM memakai hasil. Hasil basi: koneksi dijatuhkan (Drop menutup soket), tidak ada yang
   dikirim/diterbitkan (log `stale_*` beserta `stale_*_why:{entry|dead|gen|no_session}`).

## Tes dan apa yang dibuktikan

| Tes | Bukti |
|---|---|
| `clipoffer_dan_berkas_1kib_lewat_kanal_data_terikat` | seluruh alur C->D; isi 1 KiB byte-persis; event `Transfer{Verified}` di kedua sisi; semua kait dipanggil di thread engine (`hook_off_engine_thread` tidak pernah tercatat); dial/jabat tangan/pembuka/pengikatan tidak pernah di thread engine (`dial_on_engine_thread` tidak pernah tercatat); urutan `data_conn_arrived < bind_start < bound_ok` (tanpa asumsi urutan terhadap jawaban) |
| `jabat_tangan_data_lambat_tidak_menunda_loop_engine` | proksi TCP menunda 500 ms; jabat tangan terukur >= 450 ms; selama itu perintah lain (`ClipboardPause`) dibalas terburuk < 250 ms (>= 5 sampel) dan event keadaan terus terbit (>= 8, jeda maks < 300 ms) |
| `koneksi_data_sebelum_jawaban_diikat_lalu_diparkir_di_penerima` | varian `dial_early` (C->D): koneksi tiba sebelum jawaban; D MENGIKAT dulu (`bound_ok`), baru memarkir koneksi terikat (`parked`) selagi `Receiver::begin` tertahan; urutan `data_conn_arrived < bind_start < bound_ok < parked < answer_sent < unparked < received_ok`; isi benar |
| `d13_koneksi_data_tiba_sebelum_jawaban_di_pengirim_terikat_lalu_parkir` | ARAH D-13 SEBENARNYA: D (server TLS kendali) mengirim ke C (klien TLS kendali); C menjawab lalu men-dial (tanpa `dial_early`); `TransferAnswer` ke D ditahan gerbang (`answer_held`); di D `bound_ok` lalu `parked` SEBELUM `answer_recv`, belum ada data terkirim; ditahan 2,5 s setelah `parked` (> 2 s tenggat jabat tangan) tanpa `received_err`/`dial_err`/`park_expired`: parkir terikat tidak membuat pendial TimedOut karena tenggat I/O diganti kelas rute setelah terikat; setelah gerbang dibuka `answer_recv < unparked < sent_ok`, berkas byte-persis, Verified kedua sisi |
| `dua_pengendali_server_tls_menerima_koneksi_data` | B-1: D `controller=true` tetapi server TLS kendali (tanpa dialer), C klien TLS kendali; C->D DAN D->C (dua dunia) selesai byte-persis, Verified kedua sisi, D mengikat koneksi masuk (`bound_ok`), tidak ada `reject_direction`/`no_dialer` di log kedua sisi |
| `koneksi_data_masuk_di_klien_tls_kendali_ditolak_reject_direction` | B-1 negatif: koneksi data TLS nyata dari D disuntik ke C (pembuka untuk D, punya dialer) dengan offer sah: `reject_direction`, tidak ada `bind_start`/`bound_ok`/`parked`; tawaran tidak terbakar, transfer sungguhan tetap selesai |
| `dial_early_tenggat_io_penerima_diganti_setelah_terikat` | m-2(i): `dial_early` C->D; D memarkir, lepas parkir (`unparked`), `TransferAnswer` di C ditahan > 2 s SETELAH `unparked`; tanpa `received_err`, isi byte-persis. Mutasi: membuang `set_io_timeout` di `start_bind` -> tes gagal (`received_err:WouldBlock`) |
| `parkir_kedaluwarsa_ttl_menutup_koneksi_tanpa_berkas` | m-2(ii): gerbang jawaban D ditahan > 5 s -> `park_expired`; pendial C melihat `received_err`; setelah jawaban dibuka tidak ada `unparked`/`sent_*`, tidak ada berkas terbit, tidak ada Verified |
| `opener_offer_tak_dikenal_ditutup_tidak_diparkir` | M-2: peer sah (C, TLS nyata) dengan offer tak dikenal: `reject_unknown`, tidak ada `bind_start`/`bound_ok`/`parked`, pengikatan sisi pendial gagal (koneksi ditutup) |
| `opener_kedua_untuk_offer_terpakai_ditolak` | M-2: sekali pakai; koneksi kedua untuk offer yang sudah diterima: `reject_reused`, ikatan gagal; koneksi pertama (terparkir) tetap sah dan transfer selesai |
| `peer_lain_tidak_bisa_merebut_slot_tawaran_peer_a` | M-2: peer ketiga B (tepercaya oleh D, `ControlBinding` sendiri di D, koneksi data TLS nyata) dengan opener berisi offer milik A: `reject_owner`, tidak diikat/diparkir, ikatan B gagal; transfer A tetap selesai byte-persis |
| `hasil_job_basi_setelah_sesi_habis_ditolak` | token umur pengendali dijatuhkan (`on_peer_gone`) sementara hasil dial tertahan; hasil `Dialed` ditolak (`stale_dialed`), tidak ada `sent_*`, penerima melihat koneksi putus (`received_err`), tidak ada berkas terbit |
| `hasil_job_generasi_lama_setelah_sambung_ulang_ditolak` | n-6: sesi peer yang sama generasi 1 dijatuhkan, generasi 2 hidup (`session_gen=2`), tawaran dipertahankan kait; hasil `Dialed` generasi 1 (ditahan gerbang) ditolak dengan `stale_dialed_why:gen` (token baru hidup, hanya generasi yang berbeda); tidak ada `sent_*`, tidak ada event Verified di C, tidak ada berkas terbit di D |

Mutasi yang dicoba (lalu dikembalikan): menghapus `set_io_timeout` setelah terikat membuat tes D->C gagal (TimedOut
setelah 2 s); menghapus cek pemilik membuat tes peer ketiga gagal; mengganti `opens_data` dengan `is_controller()`
membuat tes dua pengendali gagal (log D: `no_dialer`, `data_conn_arrived`, `reject_direction`); membuang
`set_io_timeout` di `start_bind` membuat tes `dial_early` tenggat I/O gagal.

## Temuan dan catatan untuk WS-10, WS-30, WS-31

1. **Tidak ada tambahan kontrak `HookCtx`.** Semua operasi yang dibutuhkan alur (kirim pesan, dial, binding, emit,
   spawn, now, perms) cukup. `DataDialer::open` di pekerja dan `cx.binding(peer)` untuk sisi penerima memadai.
   **Semantik `HookCtx::data_dialer` dipertegas (dok api.rs, B-1):** `Some` JIKA DAN HANYA JIKA perangkat ini klien
   TLS koneksi kendali yang hidup untuk `peer` (pembuka data/1, D-13; dua pengendali: sisi klien koneksi yang
   dipertahankan D-06). Rute tak tersedia = `DataDialer::open` gagal, BUKAN `None`. Jadi
   `data_dialer(peer).is_some()` = predikat arah "sisi ini pembuka kanal data untuk peer". Kait WAJIB memakainya,
   bukan `is_controller()` (dua pengendali: server TLS kendali yang juga pengendali tetap PENERIMA koneksi data).
2. **Celah transport (bukan api.rs): `Connection::peer_device()` privat.** Pendengar WS-30 harus tahu `DeviceId`
   peer dari koneksi data yang baru diterima untuk memanggil `on_data_connection(peer, ..)`. Tes mengakalinya
   karena hanya ada satu peer. Usul (S-A/Opus): jadikan `pub fn peer_device(&self) -> io::Result<DeviceId>`.
   `bind_data_with` sendiri sudah menolak bila `peer_device() != binding.peer()`.
   **Diterapkan Opus WS-04:** `Connection::peer_device` kini `pub` (lihat `perubahan-g0b.md`).
3. **Parkir dilakukan KAIT, bukan engine, dan IKAT-LALU-PARKIR (keputusan K-P1, sesuai D-13/D-06).**
   `on_data_connection` menerima `Connection` by value. Aturan yang dipakai tes dan WAJIB untuk WS-31:
   (a) setelah validasi M-2 kait menjalankan `bind_data_with(&cx.binding(peer), offer)` SEGERA di pekerja
   (`cx.spawn`), tanpa menunggu `TransferAnswer`/`Receiver::begin`; lalu `set_io_timeout(kelas rute)`;
   (b) `on_job(Bound)` memeriksa ulang sesi dan entri: bila jawaban/kesiapan sudah ada -> mulai `send`/`receive`;
   bila belum -> parkir koneksi yang sudah TERIKAT; (c) koneksi terparkir TIDAK dibaca/ditulis sampai jawaban
   diproses (lepas parkir mencocokkan `(offer, peer)`); (d) parkir dibatasi PER PEER (`MAX_PARKED_PER_PEER = 4`) ditambah batas global (`MAX_PARKED_TOTAL = 16`);
   penuh -> tutup, log `park_full_dropped`; TTL 5 s dibuang di `tick` (`park_expired`); `on_peer_gone(peer)` hanya
   membuang parkir dan tawaran milik `peer` itu (peer lain tidak terganggu); `answer_declined` mengambil koneksi
   terparkir `(offer, peer)` dan men-drop-nya (log `park_declined_dropped`; D-13: jawaban menolak -> koneksi ditutup).
   Alasan: pengikatan adalah pertukaran bukti DUA arah; memarkir koneksi belum terikat membuat `DataDialer::open`
   di pendial memblokir selama parkir dan kena tenggat penyiapan 2 s (`TimedOut`) bila jawaban > 2 s. Dengan
   ikat-lalu-parkir pendial selesai dalam anggaran penyiapan, lalu `set_io_timeout` (30/120 s) membiarkan koneksi
   menunggu sampai TTL parkir 5 s (tes D->C: 2,5 s tanpa galat). Setelah `bind_data_with` sukses, kedua sisi
   WAJIB memanggil `Connection::set_io_timeout(<kelas rute>)` sebelum `send`/`receive`/parkir (cepat 30 s, lambat
   120 s); tes `dial_early_tenggat_io_penerima_diganti_setelah_terikat` membuktikannya di sisi penerima-koneksi.
   **Tenggat penyiapan (SUDAH dipenuhi WS-10):** koneksi data memakai SATU tenggat absolut penyiapan 2 s sejak
   `accept_any`/`connect_trusted` (Io dibuat) sampai `bind_data_with` selesai. `DeadlineSocket` tidak di-restart per
   frame sebelum terikat; restart per frame baru berlaku setelah terikat + `set_io_timeout`. Peer yang menetes per
   frame tetap gagal dalam ~2 s; tes `transport::tests::{acceptor,dialer}_setup_budget_*` dan
   `testkit::ws10::anggaran_penyiapan_absolut_*`. Waktu antre di thread engine sebelum `cx.spawn` bind sudah
   tercakup tenggat absolut itu (kewajiban WS-31 "mencatat waktu accept" dibatalkan, erata m-1). `set_io_timeout` pada koneksi data BELUM
   terikat kini ditolak `InvalidInput` (koneksi gagal: `BrokenPipe`), jadi anggaran tidak bisa diperpanjang tanpa
   sengaja; kait acuan memanggilnya hanya setelah `bind_data_with` sukses.
   **Batas pekerja bind (dimiliki kait WS-31 sendiri, BUKAN slot engine):** <= 8 bind serentak
   (`MAX_BINDS = 8`); penuh -> tutup koneksi (drop), log `bind_full`, tawaran tidak ditandai terpakai. Penghitung
   naik saat `cx.spawn` bind dan turun di `on_job(Bound)` baik sukses maupun gagal/basi, jadi pekerja bind WAJIB
   SELALU mengirim `Job::Bound` (termasuk saat bind gagal). Tes `bind_full` tidak dibuat di sini: KEWAJIBAN WS-31.
   Engine tetap membatasi jabat tangan masuk (D-06: 8 serentak, 2 detik, batas laju per alamat) di pendengar.
4. **Pemegang token umur** = pemilik sesi (mux). `ControlBinding` hanya `Weak`. Pada tes, menjatuhkan token
   membuat `session_ok` false di kait, `authorize` pada `transfer_channel` gagal (`BrokenPipe`), dan
   `Connection` terikat menolak I/O. Kait WS-31 sebaiknya menyediakan `authorize` dari `binding.is_alive()`
   plus pembatalan/izin langsung (seperti `authorizer()` di tes).
5. **Generasi sesi**: `cx.binding(peer).generation()` direkam saat perintah/pesan diterima dan dibandingkan di
   `on_job`. Mengandalkan `is_alive()` saja tidak cukup untuk "peer sama tersambung ulang": token baru hidup,
   tetapi generasi berbeda. Engine WS-30 wajib menaikkan generasi tiap sesi kendali baru per peer.
   `start_bind` menstempel job dengan `binding.generation()` binding yang DIPAKAI bind (bukan generasi entri);
   melanjutkan tawaran `Suspended` di sesi baru (D-13: resume <= 120 s) memperbarui generasi entri ke generasi
   binding itu (diterapkan di kait acuan), sehingga hasil bind sesi baru tidak otomatis `stale_bound`.
6. **Pembatalan** (`CancelTransfer`) tidak diuji di sini. Kait harus mengambil `Connection::shutdown_handle()`
   SEBELUM memindahkan koneksi ke pekerja agar I/O yang sedang menunggu dapat diputus (dokumentasi
   `transfer_channel`). Tidak butuh perubahan `HookCtx`.
7. **Hasil job di luar urutan; tidak ada asumsi urutan `Answer`/`Dialed`/`Bound`.** Tiap hasil dan pesan dapat
   tiba dalam urutan apa pun; kait menyimpan yang datang lebih dulu (`o.answer`, `o.conn`, parkir) dan mulai
   `send`/`receive` ketika semua prasyarat ada. Arah D-13 yang SEBENARNYA (balapan jawaban vs koneksi data) adalah
   pengirim yang adalah penerima koneksi (server TLS kendali) dan menerima koneksi masuk sebelum memproses
   `TransferAnswer`: ia mengikat lalu MEMARKIR di PENGIRIM (tes D->C). Varian `dial_early` (pembuka pengirim men-dial sebelum jawaban) memarkir di
   penerima; keduanya sah dan diuji. Tes TIDAK mengunci urutan `answer_sent < bind_start`; WS-12/WS-30 tidak boleh
   menambahkannya.
8. **Mock kendali memakai kanal memori**, bukan frame di TLS kendali: `Connection` blocking tidak dapat dibaca
   dan ditulis bersamaan dari dua thread (tenggat baca yang lewat menutup koneksi). Itu memang alasan WS-12
   membangun mux non-blocking; jalur nyata (`Connection::into_nonblocking` -> `NbConnection` -> `Mux`) belum
   disambungkan ke kait di tes ini.
9. (Keadaan G-0b; DIGANTIKAN WS-10.) Saat kait acuan ditulis, `transport.rs` masih memakai ALPN lama (`tetituts/control/1`, `data/1`) dan satu `Credentials` per peer; D-07 (multi-peer) belum dipakai jalur ini. Sejak WS-10 transport memakai `proto::ALPN_*` (`control/2`, `data/1`, `pair/1`) dan `accept_any`/`connect_trusted`; `Credentials::{connect,accept}` tersisa sebagai infrastruktur tes, dan API lama (`bind_data`, `run_authorized`, `run_controller`, `credentials_for`, `LanAdvertisement::start`) dihapus di WS-80 (G-6).
10. Kekokohan waktu: ambang 250 ms/300 ms pada tes lambat dipilih jauh di bawah 500 ms namun longgar untuk
    mesin sibuk; tes menegaskan juga bahwa jabat tangan benar-benar lambat (>= 450 ms) agar ambang bermakna.
11. **`data_dialer(peer)` dapat BERBALIK saat resolusi Duplicate (batas G2→G3, review WS-30 C-5; MENGIKAT WS-31).**
    Pada dial bersilang D-06, sesi yang kalah sudah terekspos ke kait (setelah `Hello`) sebelum koneksi lawan
    diterima, sehingga selama jendela singkat KEDUA sisi bisa sama-sama melihat `data_dialer(peer).is_some()`.
    Keadaan akhir dijamin engine: satu koneksi, pembuka data = id terkecil (tes
    `two_controllers_dialing_each_other_end_up_with_one_connection`). Karena itu kanal data WAJIB diikat ke
    generasi sesi kendali yang membukanya (`cx.binding(peer).generation()` saat perintah/pesan diterima, lihat
    butir 5), dan hasil/koneksi dari sesi yang sudah berakhir ditolak (`reject_stale`). Jangan mengandalkan
    `data_dialer` sekali baca sebagai penentu arah yang stabil: baca ulang predikat arah per sesi, dan bila
    generasi berganti di tengah jalan, jatuhkan dial/bind lama dan ulangi dari keadaan sesi baru.

## Kewajiban pemanggil (M-2): tawaran milik peer itu, arah, sekali pakai

`bind_data_with` hanya membuktikan bahwa koneksi data dan `ControlBinding` milik peer dan sesi yang sama; ia TIDAK
mengikat `offer` ke pemilik atau arah (wajar untuk lapisan transport). Maka sebelum `bind_data_with` dan sebelum
melepas parkir, `on_data_connection` (WS-31) WAJIB, di thread engine dan berurutan:

1. `peer` = `conn.peer_device()` (diperoleh pendengar; BUKAN konstanta atau peer yang dikira). Pendengar menyerahkan
   `(peer, offer, conn)`.
2. Arah (D-13): pembuka = klien TLS koneksi kendali untuk peer itu (dua pengendali: sisi klien koneksi yang
   dipertahankan D-06). Koneksi masuk hanya sah bila sisi ini BUKAN pembuka untuk `peer`
   (`cx.data_dialer(peer).is_none()`; log `reject_direction` bila tidak) dan hanya untuk tawaran yang memang menunggu
   koneksi masuk di sisi ini (pengirim atau penerima yang adalah server TLS kendali untuk peer itu).
3. `offer` ada di tawaran aktif; tak dikenal -> koneksi DITUTUP (drop), tidak diparkir, tidak diikat (`reject_unknown`).
4. Pemilik tawaran (peer lawan tawaran) == `peer` koneksi; beda -> tutup (`reject_owner`). Inilah yang mencegah
   peer tepercaya B memarkir/merebut slot tawaran A di hub multi-peer.
5. Status sah (`Offered`, `Accepted`, `Suspended`), bukan tawaran yang sudah selesai/dibatalkan.
6. Sekali pakai: tandai terpakai SECARA ATOMIK di thread engine saat diterima, sebelum `cx.spawn` bind; opener
   kedua untuk offer yang sama -> tutup (`reject_reused`).
7. Belum kedaluwarsa (`cx.now() < expires`; `reject_expired`).
8. Saat melepas parkir dan di `on_job(Bound)`/`on_job(Dialed)`, cocokkan `(offer, peer)` dan generasi sesi,
   bukan `offer` saja; hasil yang tidak cocok dijatuhkan.

Semuanya terbukti di modul `kait` (`opener_offer_tak_dikenal_...`, `opener_kedua_...`, `peer_lain_tidak_bisa_...`).
