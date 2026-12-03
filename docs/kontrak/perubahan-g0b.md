# Perubahan kontrak di G-0b (WS-04)

Dokumen ini mencatat setiap perubahan dan keputusan atas kontrak K-1..K-6 (plus
API pengikatan kanal data di `src/transport.rs`) yang dibuat WS-04 sebelum
pembekuan. Setelah review WS-04 lulus, konduktor membuat tag `kontrak-beku`;
sejak itu berkas kontrak hanya berubah lewat "Prosedur perubahan kontrak" di plan.

Semua perubahan bersifat **aditif** terhadap kode G-0, kecuali tiga perubahan
yang disengaja di K-3 sebelum ada implementor nyata: `ClipMeta.kind` menjadi
`Option`, metode wajib `ClipboardBackend::caps()`, dan varian
`ForceReason::Overflow` (lihat di bawah). Bentuk kawat
postcard (K-2) dan fixture IPC lama (K-5) tidak berubah.

## Ringkasan per kontrak

| Kontrak | Berkas | Perubahan |
|---|---|---|
| K-1 | `src/lease.rs`, `src/control_session.rs` | Tidak berubah. |
| K-2 | `src/proto.rs` | `Message::validate()`; `encode_msg_frame` dan `PartWriter::with_chunk` memanggilnya; helper `transfer_done_bounded`; dok `TransferDone`. |
| K-3 port | `src/ports.rs` | `ClipMeta.kind: Option<ClipKind>`; `ClipCaps` + `ClipboardBackend::caps()`; `ForceReason::Overflow`; `ChordMods`, `Chord::mods()`, `Chord::matches()`; aturan `ChordAction`; dok `set_chord`/`set_watchdog` dan komentar U-3 dimasukkan ke kontrak. |
| K-3 tautan | `src/transport.rs`, `src/link.rs` | API pengikatan kanal data nyata: `exporter`, `control_binding`, `send_data_offer`, `read_data_offer`, `bind_data_with`, `peer_device` (`pub`), `set_io_timeout` (putaran 1); `ControlBinding::lifetime()` (`pub(crate)`). Kewajiban pemanggil atas tawaran (M-2) dan model ikat-lalu-parkir (M-1) dicatat di bawah. |
| K-3 testkit | `src/testkit/source.rs`, `src/testkit/clipboard.rs` | `ScriptedSource` me-reset chord tiap `start` dan mencatat `Observe` setelah chord dalam `Suppress`; `MemoryClipboard::peek` kosong → `kind: None`. |
| K-4 | `src/engine/api.rs` | `ResolveAction { entry, action }`; komentar kepala (attempt/req, hexid); dok `HookCtx::data_dialer` dipertegas menjadi predikat arah per peer (putaran 2, B-1). Tambahan kait: lihat bagian "Kait (sub-tugas 3)". |
| K-5 | `fixtures/ipc/`, `tests/ipc_snapshot.rs` | Fixture baru `arg_resolve_action.json`; fixture lama tidak berubah. |
| K-6 | `src/layout_doc.rs` | Tidak berubah. `layout_doc::hexid` dinyatakan bagian kontrak beku. |

## Rincian

### K-2: validasi di sisi pengirim (M-5 review WS-00)
- `Message::validate(&self) -> io::Result<()>` memeriksa semua batas bidang yang
  ditegakkan decoder (`bounded::*`, `MAX_*`, jumlah elemen, termasuk bidang
  bersarang). Aturan: apa pun yang diterima `validate` diterima decoder lawan.
  Galat `InvalidInput`.
- `encode_msg_frame` dan `PartWriter::with_chunk` memanggil `validate` sebelum
  mengirim. `encode` generik tidak memanggilnya (dipakai juga untuk tipe lain);
  pemanggil langsung `encode` atas `Message` wajib memanggil `validate` sendiri.
- Varian tanpa bidang berbatas didaftar eksplisit di `validate`, sehingga varian
  baru memaksa keputusan (match tidak memakai `_`).
- Tes: `validate_matches_decoder_for_every_bounded_field` (19 bidang, tepat batas
  lolos keduanya, batas+1 ditolak keduanya) di `tests/proto_bounds.rs`.

### K-2: `TransferDone` melampaui 2 MiB (KENDALA laporan WS-00)
- Keputusan: bentuk `Message::TransferDone` **tidak** diubah.
- Pengirim WAJIB membangun pesan lewat
  `proto::transfer_done_bounded(offer, entries) -> Message`. Bila ukuran encode
  melebihi `MAX_MSG_BYTES`, helper membuang `renamed` (menjadi `None`) mulai dari
  entri paling belakang sampai muat. Biaya O(n), tanpa encode berulang.
- `renamed` bersifat informatif: penerima `TransferDone` (pengirim berkas) tidak
  boleh mengandalkannya selalu ada; kebenaran nama akhir ada di sisi penerima
  berkas.
- Pesan sebesar itu hanya muat lewat `PartWriter` (frame inline dibatasi 16 KiB).
- Kasus terburuk (10.000 entri × `renamed` 255 B) dites: hasil ≤ 2 MiB, lolos
  `validate`, `PartWriter`/`PartReader`, dan decode.
- `TransferOffer` dari manifest sah tidak melampaui 2 MiB (koreksi M-1 WS-00).

### K-3: `ClipMeta.kind` dapat menyatakan kosong
- `ClipMeta.kind: Option<ClipKind>`; `None` = clipboard kosong (atau jenis tak
  didukung), berbeda dari `Some(ClipKind::Text { bytes: 0 })` = teks yang
  ukurannya tak diketahui tanpa membaca isi.
- Satu-satunya perubahan bentuk; pemakai saat ini hanya `testkit/clipboard.rs`
  (diperbarui). Implementor `ClipboardBackend` (WS-21, WS-70, WS-71, WS-72)
  mengembalikan `None` untuk clipboard kosong atau jenis yang tidak didukung.

### K-3: chord darurat (n-1, n-2, n-5 review WS-00 ulang-2)
- `CaptureControl::set_chord(&self, &Chord) -> io::Result<()>` dan
  `CaptureControl::set_watchdog(&self, Option<Duration>) -> io::Result<()>`
  (ditambahkan WS-00 putaran 2) resmi menjadi bagian K-3:
  - chord yang berlaku di-reset ke `Chord::default()` (Ctrl+Option+Shift+Escape)
    pada **tiap** `start`; engine memanggil `set_chord` setelah tiap `start` dan
    saat `UpdateSettings`; chord tidak sah → `InvalidInput`, chord lama tetap;
  - deteksi dalam `Suppress` → capture sendiri turun ke `Observe` (gagal-terbuka),
    menelan tuts chord, lalu mengirim `Captured::Chord(ReturnLocal)`;
  - watchdog: `None` = mati (bawaan, juga sejak tiap `start`); terlampaui →
    `Observe` + `ForceLocal(Watchdog)`; nilai dari `DevHooks.capture_max_secs`.
- **Aturan pencocokan (n-2):** cocok pada `Down` tuts `key` saat himpunan modifier
  yang tertahan SAMA PERSIS dengan modifier chord (ctrl/alt/shift/meta, tanpa
  memandang sisi). Superset dan subset tidak cocok. Setelah cocok, `Down`,
  auto-repeat, dan `Up` tuts itu ditelan; modifier yang sudah terkirim ke tujuan
  dilepas lewat aturan pelepasan sesi (WS-13). Chord tak sah tidak pernah cocok.
  Keempat adaptor memakai fungsi murni yang sama:
  `Chord::matches(&self, held: ChordMods, usage: u16) -> bool` dengan
  `pub struct ChordMods { ctrl, alt, shift, meta }` dan `Chord::mods()`.
- **`ChordAction` (n-1):** capture HANYA mengirim `ChordAction::ReturnLocal`.
  Router menafsirkannya: bila Broadcast → akhiri Broadcast dan kembali lokal;
  selain itu → kembali lokal. `ChordAction::StopBroadcast` adalah cadangan yang
  tidak dikirim adaptor capture (varian dipertahankan demi bentuk enum).

### K-3 testkit: `ScriptedSource` (n-3)
- `start` me-reset chord ke `Chord::default()`; `SourceHandle::current_chord()`
  setelah start ulang = bawaan sampai `set_chord` berikutnya.
- Saat skrip memancarkan `Captured::Chord(_)` dan mode terakhir `Suppress`,
  `Observe` dicatat di riwayat `modes` (meniru gagal-terbuka).

### K-3 tautan: pengikatan kanal data (sub-tugas 2)
Tanda tangan final di `impl Connection` (`src/transport.rs`):

```rust
pub fn exporter(&self, label: &[u8], context: &[u8]) -> io::Result<[u8; 32]>;
pub fn control_binding(&self, lifetime: Weak<()>, generation: u64) -> io::Result<ControlBinding>;
pub fn send_data_offer(&mut self, offer: OfferId) -> io::Result<()>;
pub fn read_data_offer(&mut self) -> io::Result<OfferId>;
pub fn bind_data_with(&mut self, binding: &ControlBinding, offer: OfferId) -> Result<()>;
pub fn peer_device(&self) -> io::Result<DeviceId>;   // sidik jari sertifikat peer (temuan sub-tugas 3)
pub fn set_io_timeout(&mut self, timeout: Duration) -> io::Result<()>; // putaran 1 review WS-04 (D-13)
```

- `control_binding` hanya pada koneksi kendali yang hidup. Rahasia = exporter
  `EXPORTER-Tetituts-Control-Bind-v2` (tanpa konteks), 32 byte, sama di kedua
  ujung; peer = sidik jari sertifikat lawan. `into_nonblocking` (WS-10) memanggil
  ini sebelum status TLS pindah ke mux; pemanggil memegang `Arc<()>` token umur
  dan menyerahkan `Weak`-nya. `control_binding` menerima `Weak` apa pun, jadi umur
  kanal data tidak lagi terkait otomatis dengan koneksi kendali (n-6 review
  WS-04). Karena itu **`into_nonblocking` (WS-10) adalah SATU-SATUNYA tempat yang
  membuat `Arc<()>` token umur dan memanggil `control_binding`** di kode produksi;
  token diserahkan ke pemilik sesi (mux, WS-12), yang WAJIB menjatuhkannya begitu
  koneksi kendali gagal, ditutup, atau digantikan. Pemanggil lain tidak membuat
  token sendiri.
- `send_data_offer`: hanya klien TLS koneksi data, sekali, sebelum terikat; satu
  frame 16 byte. `read_data_offer`: hanya server, sekali, bertenggat soket;
  pembuka yang bukan 16 byte menutup koneksi. Pembuka kedua ditolak tanpa
  menutup koneksi.
- `bind_data_with`: bukti tiap sisi =
  `HMAC-SHA256(rahasia, "tetituts-data-bind-v2" ‖ exporter_data ‖ peran)`, dengan
  `exporter_data` = exporter koneksi data berlabel `EXPORTER-Tetituts-Data-v1` dan
  konteks `offer_id`, `peran` = `client`/`server` TLS koneksi data; dibandingkan
  waktu-konstan. Ditolak (dan koneksi ditutup) bila: bukan kanal data, pembuka
  belum ada atau berbeda dari `offer`, binding mati, peer koneksi data ≠
  `binding.peer()`, atau bukti salah.
- Sebelum terikat, `read_frame`/`write_frame` gagal `PermissionDenied`. Setelah
  terikat koneksi hanya memegang `Weak`; begitu token umur hilang, I/O gagal
  `BrokenPipe` dan pengikatan baru dengan binding itu gagal, juga setelah peer
  yang sama tersambung ulang (binding sesi baru berhasil).
- `bind_data` lama (tanpa `ControlBinding` dan tawaran) dihapus di WS-80 (G-6); satu-satunya pengikat kanal data adalah `bind_data_with` (nama tidak diganti). `Credentials::{connect,accept}` tetap ada sebagai infrastruktur tes, bukan jalur produksi.
- `set_io_timeout` (ditambahkan putaran 1 review WS-04, aditif): mengganti
  tenggat I/O per frame untuk operasi berikutnya (tenggat dihitung ulang di awal
  tiap baca/tulis frame); nol ditolak `InvalidInput`. Sejak putaran 2 (B-2) koneksi
  data yang BELUM terikat ditolak `InvalidInput` (anggaran penyiapan D-06 tidak
  dapat diperpanjang sebelum pengikatan) dan koneksi yang sudah gagal ditolak
  `BrokenPipe`; pada koneksi kendali nilai diterima (tidak dipakai jalur kait).
  Begitu `bind_data_with` sukses kedua sisi memanggil `set_io_timeout` dengan
  nilai kelas rute (cepat 30 detik, lambat 120 detik) sebelum memarkir, mengirim,
  atau menerima.
- **Anggaran penyiapan koneksi data (keputusan putaran 2, B-2a).** Yang berlaku
  sebagai kontrak: SATU tenggat penyiapan 2 detik (D-06) sejak `accept`/`connect`
  sampai `bind_data_with` selesai, di kedua sisi, termasuk waktu antre di thread
  engine sebelum pekerja bind dijadwalkan. **Sudah dipenuhi WS-10:** satu tenggat
  absolut sejak `accept_any`/`connect_trusted` (Io dibuat) sampai `bind_data_with`,
  tanpa restart per frame; restart per frame baru berlaku setelah `set_io_timeout`.
  Tes: peer yang menunda tiap langkah penyiapan < 2 detik tetapi jumlahnya > 2 detik
  ditolak `TimedOut` di kedua sisi (`transport::tests::{acceptor,dialer}_setup_budget_*`,
  `testkit::ws10::anggaran_penyiapan_absolut_*`). Kewajiban WS-31 "mencatat waktu
  `accept`" dibatalkan (erata m-1): tenggat absolut itu sudah mencakup waktu antre.
  Tanda tangan API tidak berubah.

#### Kewajiban pemanggil atas tawaran (M-2 review WS-04)
`bind_data_with` hanya membuktikan bahwa koneksi data dan `ControlBinding` milik
peer dan sesi kendali yang sama; ia **tidak** mengikat `offer` ke pemilik atau
arah (wajar untuk lapisan transport). Pemanggil (engine WS-30, kait WS-31) WAJIB,
di thread engine, SEBELUM menjadwalkan `bind_data_with` untuk koneksi masuk dan
SEBELUM melepas koneksi dari parkir:
1. `offer` ada di tawaran aktif dan peer lawan tawaran itu == `conn.peer_device()`
   (pendengar memperoleh peer dari `conn.peer_device()`, bukan dari asumsi);
2. arah sesuai: koneksi masuk hanya untuk tawaran yang memang menunggu koneksi
   masuk di sisi ini (sisi ini bukan pembuka `data/1` untuk peer itu, yaitu bukan
   klien TLS koneksi kendali dengan peer itu, D-13; dua pengendali: sisi koneksi
   yang dipertahankan D-06). Predikatnya `cx.data_dialer(peer).is_none()`, BUKAN
   `!cx.is_controller()` (putaran 2, B-1), baik sisi ini pengirim maupun penerima
   berkas;
3. status sah (`Offered`, `Accepted`, atau `Suspended`) dan belum kedaluwarsa;
4. sekali pakai: tandai terpakai secara atomik di thread engine saat koneksi
   diterima; koneksi kedua untuk offer yang sama ditolak;
5. opener untuk tawaran tak dikenal, milik peer lain, arah salah, terpakai, atau
   kedaluwarsa **ditutup, tidak diparkir dan tidak diikat**;
6. saat melepas parkir, cocokkan pasangan `(offer, peer)`, bukan `offer` saja.
Tanpa aturan ini peer tepercaya B yang mengetahui `offer` milik A dapat merebut
slot transfer A (DoS/pembajakan slot; isi tetap diverifikasi hash). Dibuktikan
di `tests/contract_slice.rs` modul `kait` (offer tak dikenal ditutup; peer B
tidak dapat merebut slot A).

### K-4: argumen IPC `transfer_resolve`
- `ResolveAction { pub entry: String, pub action: EntryAction }` (serde) dengan
  `into_pair()` dan `From` dua arah ke `(String, EntryAction)`. JSON:
  `{ "entry": "...", "action": { "type": "rename", "name": "x" } }`.
  Desktop (WS-40) memakainya untuk `transfer_resolve`; fixture
  `fixtures/ipc/arg_resolve_action.json`.

### K-5: `attempt` dan `req` sebagai angka (dikonfirmasi)
- `attempt` dan `req` tetap angka JSON u64 (penghitung, < 2^53, dites di
  `tests/ipc_snapshot.rs`). Ini pengecualian sadar atas kalimat K-5 "pengenal
  buram selalu string": keduanya penghitung lokal, bukan pengenal kriptografis.
  `OfferId` dan `DeviceId` tetap string hex huruf kecil.

### K-5/K-6: `layout_doc::hexid` (n-4)
- `layout_doc::hexid` beserta submodul `id32`, `id32_opt`, `id32_vec`, `id32_set`,
  `id32_map` adalah bagian kontrak beku K-5/K-6 (dipakai `proto.rs` dan
  `engine/api.rs`). WS-13, pemilik `layout_doc.rs` di G-1, tidak boleh mengubah
  nama atau bentuknya tanpa prosedur perubahan kontrak. Modul tidak dipindah.

### Kait (sub-tugas 3)
Rincian dan catatan untuk WS-10/WS-30/WS-31: `docs/kontrak/kait.md`. Dibuktikan di
`tests/contract_slice.rs` modul `kait` (macOS/Linux, karena `Receiver` nyata
hanya di sana): dua engine tiruan dengan `HookHost` dan `SharingHooks` di atas
koneksi kendali TLS loopback nyata; satu `ClipOffer` dan satu berkas 1 KiB lewat
kanal data terikat (`transfer_channel` + `Receiver`), dengan dial, pembuka, dan
pengikatan di pekerja `cx.spawn` serta hasil lewat `on_job`; jabat tangan data
500 ms tidak menunda perintah lain (< 250 ms) maupun event keadaan; koneksi data
yang tiba sebelum `TransferAnswer` diproses diikat lalu diparkir (arah D-13: pengirim
bukan pengendali memarkir koneksi terikat sampai jawaban diproses); hasil job dari
sesi yang sudah habis atau generasi sesi lama ditolak.
- **Tidak ada tambahan pada `HookCtx`/`HookHost`/`DataDialer`/`JobTx`.**
- Tambahan di transport: `Connection::peer_device()` dijadikan `pub` agar
  pendengar (WS-30) dapat memanggil `on_data_connection(peer, ..)`.
- Aturan untuk engine WS-30: generasi sesi WAJIB naik tiap sesi kendali baru per
  peer (kait membandingkan `binding.generation()` di `on_job`; `is_alive()` saja
  tidak cukup saat peer yang sama tersambung ulang); pekerja jabat tangan masuk
  dibatasi sesuai D-06.
- Aturan untuk kait WS-31: parkir koneksi dilakukan kait (batas jumlah per peer
  dan global, kedaluwarsa di `tick`, `on_peer_gone(peer)` dan jawaban menolak
  membuang hanya milik peer/tawaran itu); bind serentak dibatasi kait sendiri;
  arah kanal data ditentukan `cx.data_dialer(peer).is_some()`, bukan
  `is_controller()`; ambil `shutdown_handle()`
  sebelum koneksi pindah ke pekerja agar `CancelTransfer` dapat memutus I/O;
  kewajiban atas tawaran (M-2) di bagian K-3 tautan di atas.
- **Keputusan model parkir (M-1 review WS-04): ikat-lalu-parkir, sesuai D-13 dan
  D-06 (tidak ada perubahan keputusan plan).** Irisan awal memarkir koneksi yang
  BELUM terikat dan baru mengikat setelah jawaban; itu bertentangan dengan D-13
  ("memarkir koneksi terikat") dan D-06 (tenggat 2 detik mencakup pengikatan), dan
  membuat pendial (yang menunggu bukti lawan di `bind_data_with`) terblokir selama
  parkir sehingga gagal `TimedOut` bila jawaban butuh > 2 detik. Model yang
  berlaku: koneksi masuk → pekerja jabat tangan + pembuka (≤ 2 detik) →
  `on_data_connection` di thread engine memeriksa kewajiban M-2 lalu segera
  menjadwalkan `bind_data_with` di pekerja (anggaran penyiapan: lihat keputusan
  B-2a di "K-3 tautan"; batas bind serentak milik kait, lihat putaran 2) →
  `on_job(Bound)` memeriksa ulang sesi dan generasi → bila jawaban
  sudah diproses mulai kirim/terima, bila belum simpan koneksi TERIKAT di parkir
  ≤ 5 detik (setelah `set_io_timeout` kelas rute). Koneksi terikat yang diparkir
  tidak dibaca/ditulis sampai jawaban diproses; ditutup bila jawaban tidak datang,
  menolak, sesi habis, atau peer hilang. Tes acuan menguji arah D-13 yang
  sebenarnya (tujuan bukan pengendali mengirim berkas ke pengendali; pengendali
  menjawab lalu men-dial; jawaban ditahan sehingga koneksi data tiba lebih dulu;
  parkir > 2 detik tanpa `TimedOut`), dan tidak lagi mengunci urutan
  `answer_sent < bind_start`.

### API rustls untuk D-07/D-08 (sub-tugas 6)
Lihat `docs/kontrak/rustls-d07.md`. Ringkasan: A-5 terpenuhi di rustls 0.23.46
(`server::Acceptor`, verifier kustom lewat `dangerous()`, alert `unknown_ca`
untuk sertifikat tak dikenal dan trust store kosong; resumption mati dengan
`ClientConfig.resumption = Resumption::disabled()` di klien serta
`NoServerSessionStorage` + `send_tls13_tickets = 0` di server). D-07 dapat
dijalankan; dua usulan klarifikasi (sisi pemrakarsa `pair/1` butuh
`ServerCertVerifier` kustom; pencocokan ulang sertifikat setelah jabat tangan
sebagai penjaga kedua) dan risiko alert hilang karena RST di TCP diteruskan ke
WS-10/WS-11/WS-12. Tidak ada perubahan D-08.
Koreksi putaran 1 (m-3 review WS-04): rustls TLS hanya menolak sendiri
(`no_application_protocol`) bila klien MENAWARKAN ALPN yang tidak cocok; ClientHello
TANPA ekstensi ALPN diteruskan dengan `alpn_protocol() == None`. Pemilih `Acceptor`
(WS-10) WAJIB menolak eksplisit ClientHello tanpa ALPN, dan setelah jabat tangan
`alpn_protocol()` wajib `Some` dan sama dengan konfigurasi yang dipilih
(dibuktikan `d07::tanpa_alpn_ditolak`). Catatan pola mux untuk WS-12:
`docs/kontrak/pola-mux.md`.

### Kecocokan port per OS (sub-tugas 4 dan 5)
`docs/kontrak/kecocokan-port.md` memetakan tiap metode/tipe K-3 ke macOS,
Windows, X11, dan Wayland; `docs/kontrak/ketidakpastian.md` (KT-1..KT-12)
menunjukkan bahwa tiap kemungkinan hasil termuat K-3 dan menyebut WS penutupnya
(WS-20, WS-21, WS-70, WS-71, WS-72, WS-74). Isi berstatus dokumentasi API, belum
diuji di perangkat (penanda [K]/[D]/[?]). Celah yang mengubah K-3 dan
diputuskan Opus:
- **U-1 (diterima):** `pub struct ClipCaps { pub text: bool, pub files: bool }`
  dan metode wajib `ClipboardBackend::caps(&self) -> ClipCaps`, sumber bit
  `CLIP_TEXT`/`CLIP_FILES` di `Hello.caps`. `MemoryClipboard` menerapkannya.
- **U-2 (diterima):** `ForceReason::Overflow`: antrean `SyncSender<Captured>`
  macet melewati ambang → adaptor turun ke `Observe` lalu mengirim
  `ForceLocal(Overflow)`; sumber tetap hidup.
- **U-3 (diterima, hanya komentar):** butir (a)..(o) di dok `src/ports.rs`
  (penghalang, `MoveTo` tidak pernah dari sumber, peta jenis galat, perilaku
  Wayland untuk `Suppress`/`warp`/`any_held`, `start` boleh memblokir dan
  dipanggil dari pekerja, kebijakan antrean penuh, dll.).
- **Koreksi `ClipMeta.kind`:** `Some(Text { bytes: 0 })` = teks berukuran tak
  diketahui tanpa membaca isi (selaras `proto::ClipKind`); `None` = kosong atau
  jenis tak didukung.
- Keterbatasan diterima T-1..T-18 tercatat di bagian 5 dokumen itu beserta WS
  pemiliknya. Syarat untuk engine (bukan perubahan K-3), diteruskan ke WS-13 dan
  WS-30: galat `warp` tidak fatal; jangan memberi lease tujuan ke host yang sedang
  `Suppress`; di Wayland fokus manual dan Broadcast tidak dapat memulai capture.

### K-LAPORAN (kontrak WS-03)
Format dan CLI disalin di `docs/kontrak/laporan-uji-diri.md`. Ambiguitas yang
dicatat saat penyalinan diputuskan sesuai perilaku pembaca nyata
(`desktop/packaging/selftest.sh`):
- `mode` di laporan: penulis WAJIB mengisi nilai yang sama dengan argumen
  `--self-test <mode>` (pola `[a-z-]+`). Pembaca tidak memeriksanya.
- `version`: penulis menulis `1`. Nilai lain hanya menghasilkan peringatan.
- `actions`: daftar tidak kosong. Tiap aksi WAJIB punya `name` (string tidak
  kosong; disarankan unik dalam satu laporan, kebab-case) dan `status` ∈
  `pass|fail|skip`; `detail` opsional (teks bebas). Bidang lain diabaikan.
- Kode keluar `selftest.sh`: 0 semua lulus; 1 ada `fail`; 3 laporan tidak ada
  atau tidak sah; 4 ada `skip` tanpa `fail` (tidak dihitung lulus); 2 argumen
  salah atau prasyarat tidak terpenuhi (keduanya kode 2, dibedakan lewat pesan).

## Status temuan yang diteruskan ke WS-04

| Asal | Butir | Keputusan |
|---|---|---|
| review-WS-00 M-5 | validasi pengirim | `Message::validate` di encoder (K-2). |
| review-WS-00 catatan | `ClipMeta.kind` kosong | `Option<ClipKind>` (K-3). |
| review-WS-00 catatan | attempt/req angka vs string | Tetap angka u64, dikonfirmasi (K-5). |
| review-WS-00 catatan | argumen `transfer_resolve` | `ResolveAction` (K-4). |
| laporan-WS-00 | `TransferDone` > 2 MiB | `transfer_done_bounded`, bentuk tetap (K-2). |
| review-WS-00-ulang-2 n-1 | `StopBroadcast` | Capture hanya `ReturnLocal`; `StopBroadcast` cadangan. |
| review-WS-00-ulang-2 n-2 | pencocokan chord | Cocok persis + `Chord::matches`. |
| review-WS-00-ulang-2 n-3 | `ScriptedSource` | Reset tiap `start` + catat `Observe`. |
| review-WS-00-ulang-2 n-4 | `hexid` | Dinyatakan kontrak beku, tidak dipindah. |
| review-WS-00-ulang-2 n-5 | `set_chord`/`set_watchdog` di docs | Dicatat di dokumen ini (K-3). |
| WS-03 | K-LAPORAN | `laporan-uji-diri.md` + klarifikasi di atas. |

## Perbaikan putaran 1 (review-WS-04.md)

| Butir | Keputusan |
|---|---|
| M-1 model parkir | Ikat-lalu-parkir sesuai D-13/D-06; `set_io_timeout` aditif; tes arah D-13 sebenarnya; asersi `answer_sent < bind_start` dihapus (bagian "Kait"). |
| M-2 kepemilikan tawaran | Kewajiban pemanggil (pemilik == `peer_device()`, arah, status, sekali pakai atomik, kedaluwarsa, tolak tak dikenal) dicatat di "K-3 tautan" dan `kait.md`; kait acuan diperbaiki + tes. |
| m-3 ClientHello tanpa ALPN | Ditolak eksplisit oleh pemilih `Acceptor` + asersi ALPN setelah jabat tangan; `rustls-d07.md` dikoreksi; tes `d07::tanpa_alpn_ditolak`. |
| m-4 tes polling sibuk | `loop_iterations` wajib (panic bila `None`); WS-12 wajib mengekspos penghitung putaran untuk tes (`pola-mux.md`). |
| m-5 tes kawat | Tes in-module `transport.rs`: opener ganda di kawat dan bukti untuk offer lain ditolak. |
| n-6 | Tes generasi sesi saat sambung ulang di modul `kait`; `into_nonblocking` satu-satunya pembuat token umur (bagian "K-3 tautan"). |

## Perbaikan putaran 2 (review-WS-04-ulang-1.md)

| Butir | Keputusan |
|---|---|
| B-1 arah kanal data | Opsi (a), tanpa API baru: dok K-4 `HookCtx::data_dialer` dipertegas, `Some` **jika dan hanya jika** perangkat ini klien TLS koneksi kendali hidup untuk `peer` (D-13; dua pengendali: sisi klien koneksi yang dipertahankan D-06); rute tak tersedia ditandai `DataDialer::open` yang gagal, bukan `None`. Predikat arah = `cx.data_dialer(peer).is_some()` ("sisi ini pembuka untuk `peer`"), bukan `is_controller()`. `kait.md` dikoreksi; kait acuan memakai helper `opens_data`; tes `kait::dua_pengendali_server_tls_menerima_koneksi_data` (C→D dan D→C, D pengendali tetap server TLS kendali; gagal dengan kode lama: `no_dialer` + `reject_direction`) dan `kait::koneksi_data_masuk_di_klien_tls_kendali_ditolak_reject_direction`. **Kewajiban WS-30:** `HookHost::data_dialer` mematuhi semantik ini. |
| B-2a anggaran 2 detik | SATU tenggat penyiapan 2 detik dari `accept`/`connect` sampai `bind_data_with` selesai (lihat "K-3 tautan"). Transport G-0 sempat me-restart tenggat per frame (terburuk ≈ 4 × 2 detik per sisi); celah itu SUDAH ditutup WS-10 (satu tenggat absolut, tes `transport::tests::{acceptor,dialer}_setup_budget_*`; lihat "K-3 tautan"). Klaim "bind dihitung di dalam 2 s" dihapus. `set_io_timeout` kini menolak koneksi data belum terikat (`InvalidInput`) dan koneksi gagal (`BrokenPipe`); diuji di `transport::tests::set_io_timeout_rejects_zero_and_replaces_the_deadline_per_frame`. |
| B-2b batas pekerja bind | Pemilik: kait WS-31, bukan slot engine. ≤ 8 bind serentak; penuh → koneksi ditutup, log `bind_full`, tawaran tetap sah. Kalimat "dihitung dalam batas pekerja jabat tangan masuk D-06" dihapus. Kait acuan menerapkan `MAX_BINDS = 8`; **tes `bind_full` kewajiban WS-31**. |
| m-1 keadilan parkir | Kait acuan: `MAX_PARKED_PER_PEER = 4` + `MAX_PARKED_TOTAL = 16`; `on_peer_gone(peer)` hanya membuang milik peer itu; jawaban menolak men-drop koneksi terparkir `(offer, peer)` (`park_declined_dropped`). **Tes khusus dua perilaku terakhir kewajiban WS-31.** |
| m-2 kewajiban tak teruji | Tes `kait::dial_early_tenggat_io_penerima_diganti_setelah_terikat` (gagal `WouldBlock` tanpa `set_io_timeout` di sisi penerima-koneksi) dan `kait::parkir_kedaluwarsa_ttl_menutup_koneksi_tanpa_berkas` (TTL 5 s → `park_expired`, tidak ada berkas terbit). |
| n-1 | `IDLE_MAX_ROUNDS` = 5 (idle terukur 0 putaran); `pola-mux.md` selaras. |
| n-2 | `start_bind` menstempel job dengan `binding.generation()` yang dipakai; melanjutkan tawaran `Suspended` di sesi baru memperbarui generasi entri (`kait.md` butir 5). |
| n-3 | Perilaku `set_io_timeout` pada koneksi kendali dan koneksi gagal didokumentasikan (lihat B-2a). |

## Batas G2→G3 (perubahan aditif K-4/K-5, 2026-11-30)

Dasar: KEPUTUSAN-KONTRAK konduktor 2026-11-30 atas USULAN-KONTRAK WS-52 (a)(b)(c)
dan WS-16 (`TailscaleView.detail`), KLARIFIKASI `PeerName`, dan ERATA KEWAJIBAN
WS-53. Semua bidang baru ber-`#[serde(default)]` dan **dihilangkan dari JSON saat
bernilai bawaan** (`skip_serializing_if`), sehingga semua fixture IPC lama
byte-identik dan JSON lama terurai ke bawaan. Engine G2 belum mengisinya (selalu
bawaan); UI tidak boleh menebak nilainya.

| Bidang (`src/engine/api.rs`) | Tipe / JSON | Bawaan (tidak dikirim) | Pengisi (G3) |
|---|---|---|---|
| `PeerName` (struct baru) | `{ "device": <DeviceId hex 64>, "name": <string> }` | - | - |
| `TransferView.origin` | `Option<PeerName>` | `None` | WS-31 |
| `TransferView.relay` | `bool` | `false` | WS-31 |
| `ClipboardView.origin` | `Option<PeerName>` | `None` | WS-31 |
| `ClipboardView.recipient` | `Option<PeerName>` | `None` | WS-31 |
| `FocusState.evicted` | `Vec<DeviceId>`, larik hex 64 (`hexid::id32_vec`); hanya saat `mode = broadcast` | kosong | WS-30 lanjutan / WS-40 |
| `TailscaleView.detail` | `Option<String>` (mis. `"NeedsLogin"`) | `None` | WS-30 lanjutan / WS-40 |
| `codes::MANUAL_FULL` | kode `EngineError` `"alamat_manual_penuh"` | - | engine (sudah dipakai WS-30) |

Catatan:
- `ClipboardView` tidak lagi `Copy` (memuat `String`); bentuk JSON tidak berubah.
- `PeerName` dibandingkan lewat `device`, bukan `name`. `TransferView.peer` tetap
  peer koneksi; `origin` = perangkat asal berkas (mis. B pada alur B → hub → C).
- `evicted` = anggota yang dikeluarkan dari Broadcast yang sedang berjalan
  (gagal/kedaluwarsa) sementara anggota lain lanjut; dikosongkan saat Broadcast baru.
- K-5: fixture baru `fixtures/ipc/app_state_g3.json` (varian `app_state` dengan semua
  bidang di atas terisi) dikunci oleh `snapshot_app_state_g3`; tes
  `g3_fields_absent_by_default` membuktikan bawaan tidak diserialisasi dan
  `app_state.json` lama terurai ke bawaan. Fixture ini juga disematkan di
  `desktop/src/dev_hooks.rs` (`FIXTURES`) dan terbaca harness UI sebagai event
  `app_state_g3`.

### Makna `PeerView.addresses` (ERATA WS-53 butir 2)

`PeerView.addresses` = `PeerRecord.addresses` = `RouteBook::persisted_addresses`
(WS-16, `src/routes.rs`), urutan coba, bentuk kanonis `RouteTarget`:

- `host:port` kanonis: `1.2.3.4:24832`, `[::1]:24832`, `[fe80::1%4]:24832`,
  `nama.host:24832` (port wajib; huruf kecil). Entri tanpa awalan = alamat yang
  dimasukkan pengguna (sumber Manual), paling banyak 8 per peer
  (`MAX_MANUAL_TARGETS`); alamat ke-9 ditolak dengan `alamat_manual_penuh`, bukan
  mengusir yang lama.
- `ble://<id>`: rute Bluetooth (id kandidat BLE buram, sama dengan
  `CandidateView.ble_id`).
- `last:<kanonis>`: paling banyak SATU alamat ingatan, yaitu rute terakhir yang
  berhasil bila bukan Manual (hasil penemuan LAN/Tailscale/BLE). Bukan niat
  pengguna; tidak dihitung dalam batas 8 Manual dan UI tidak menampilkannya
  sebagai alamat Manual (hitung `addresses` tanpa awalan `last:`).

### ERATA K-2: pelanggaran `origin`/`explicit` ditolak, koneksi tidak ditutup (WS-80 Perbaikan 1, C-9)

Plan (aturan otorisasi K-2) menulis: peer yang bukan pengendali tidak boleh mengirim
`origin` selain dirinya atau `ClipOffer { explicit: true }`; "pelanggaran menutup
koneksi". Perilaku yang dikirim (dan yang mengikat sampai kontrak `HookCtx` diubah):

- `ClipOffer` dari peer yang bukan `Role::Controller` (termasuk `origin` asing atau
  `explicit: true`) **ditolak per pesan**: `ClipResult { applied: false }`, staging berkas
  tawaran itu dibatalkan, clipboard tidak disentuh (`src/clip_sync.rs` `handle_offer`;
  tes `ordinary_peer_cannot_forge_origin_or_explicit`). `origin` tetap tidak pernah
  dipakai untuk keputusan kepercayaan.
- `TransferOffer` dengan `origin.id != peer` dari non-pengendali menghasilkan
  `Effect::CloseConnection { why: "transfer_origin_spoofed" }`, yang oleh
  `src/engine/sharing/xfer.rs` diterjemahkan menjadi `EngineEvent::Notice`
  (`transfer_protocol_violation`); koneksi **tidak** ditutup.
- Alasan: `HookCtx` (`src/engine/api.rs`, kontrak beku) tidak punya operasi penutup
  koneksi, dan WS-80 tidak menambah fitur. Menutup koneksi membutuhkan KONTRAK baru
  (mis. `HookCtx::close(peer, why)`) yang diputuskan konduktor di luar G-6.
- Dampak: peer tepercaya yang nakal tidak diputus, tetapi tidak bisa menulis clipboard
  atau memulai transfer atas nama pihak lain. Tercatat di `docs/laporan-akhir.md` bagian 7.

## Konfirmasi perpindahan kendali dan progres clipboard berkas

- **K-3.** `CaptureControl::set_mode(Suppress)` mengonfirmasi bahwa backend
  sudah menahan input lokal dan pointer. `park_cursor` menunggu hasil backend
  bila perlu penjangkaran tambahan. `suppress_started_at` menandai pengalihan
  kepemilikan dalam domain jam `Captured::Input.at`. Implementasi dengan nilai
  bawaan `None` memakai waktu ACK aktor sebagai batas. Engine menerbitkan fokus
  dan posisi masuk setelah konfirmasi. Kegagalan mengakhiri lease serta
  memulihkan input lokal.
- **K-2.** `Caps::CLIP_PREPARE_PROGRESS` memakai bit 11. Pesan Normal
  `ClipPrepareProgress { offer, entries_seen, bytes_hashed }` ditambahkan pada
  indeks 25. Engine mengirimnya hanya pada koneksi yang menegosiasikan bit itu.
  Progres harus maju pada reservasi, kaki, dan generasi yang cocok. Kaki lama
  tetap menerima format yang sama dan dapat mencapai tenggat persiapan bila
  manifest belum muncul.
- **Bukti kompatibilitas.** `ws4_k2_wire_legacy_and_progress` mengunci byte
  pesan lama serta prioritas progres. Pengujian Sharing/Xfer mencakup relay
  dengan kombinasi kemampuan peer lama dan baru. `engine_sharing` menguji
  ketiga topologi dengan retry, timeout, dan penerbitan cache terverifikasi.
