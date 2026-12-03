# Spike drag native macOS (WS-75)

Dokumen hasil spike WS-75 (butir L-18). Ringkas dan jujur: yang tertulis `lulus` hanya yang dibuktikan perintah tanpa izin; semua perilaku drag nyata `terblokir-manusia`. Kode spike BUKAN port produk; port drag hanya berupa usulan (bagian 6).

## 1. Ringkasan dan keputusan

**Keputusan tercatat sekarang: BERHENTI (bawaan; H-4 belum dilakukan).** Plan WS-75 sub-tugas 6: "Tanpa H-4 keputusannya 'berhenti' secara bawaan."

| Butir | Status |
|---|---|
| L-18 (keputusan spike drag) | `terblokir-manusia (H-4)`; H-4 juga butuh H-1a dan H-1b |
| H-1a (identitas signing), H-1b (izin Accessibility/Input Monitoring) | belum dilakukan |
| H-4 (10 percobaan per langkah) | belum dilakukan |
| Probe dijalankan dalam mode GUI | belum pernah |

**Syarat berubah ke "lanjut":** kelima kriteria terima plan terpenuhi pada hasil H-4 (bagian 8): (1) daftar berkas terbaca >= 9 dari 10; (2) drag native berakhir dengan berkas di subfolder pilihan; (3) langkah 3 (gesture seluruhnya dari injektor) berhasil >= 9 dari 10; (4) Escape membatalkan tanpa sisa; (5) sumber tetap utuh. Kurang satu saja = tetap berhenti.

**Dampak keputusan "berhenti"** (menurut plan dan `docs/gerbang/GF-DRAG.md`):
- WS-76 (drag Mac ke Mac, bersyarat pada WS-75 "lanjut") tidak dijalankan; port drag tidak ditambahkan penjaga kontrak di batas G-4/G-5.
- Arah `X-DRAG-macos-macos` berstatus `belum dikerjakan` (kerangka `platform/macos/src/drag.rs` tetap `Unsupported`).
- Q-9(a) (tulis kode Windows/X11 di G-5) diperlakukan sebagai Q-9(b); WS-79 tertunda dan memulai dengan spike dan usulan port sendiri.
- Syarat rilis Q-10(b) (minimal satu arah drag lintas OS `lulus`) tidak dapat dipenuhi sampai WS-79 menghasilkan kode; itu keadaan yang dicatat, bukan kegagalan gerbang.
- Spike satu Mac ini bukan bukti GF-DRAG (GF-DRAG: "spike satu Mac (WS-75, L-18) bukan bukti GF-DRAG"). Zona drop tetap jalur sementara.

## 2. Lingkungan

| Butir | Nilai |
|---|---|
| macOS host (tempat kode dibangun dan diuji) | 27.3 (build 26C5047e) |
| Perangkat/versi macOS untuk H-4 | belum ada (isi saat H-4: versi, build, Finder) |
| Identitas signing | belum dibuat (H-1a). Nama yang dipakai skrip: "Tetituts Local Dev" |
| Bundel | `~/Applications/Tetituts-dev/Tetituts.app` (atau `$TETITUTS_DEV_HOME`), pengenal `local.tetituts.desktop`; executable probe tampil sebagai `Contents/MacOS/tetituts-desktop` (README packaging) |
| Peluncuran | wajib lewat `open -n -W` (bukan menjalankan biner dalam bundel dari terminal; izin akan diatribusikan ke terminal) |

Manifest `platform/macos/Cargo.toml` (hanya fitur, tanpa crate baru): `objc2-foundation` + `NSGeometry`; `objc2-app-kit` + `NSDragging`, `NSDraggingItem`, `NSDraggingSession`, `NSFilePromiseProvider`, `NSFilePromiseReceiver`. `platform/macos/Cargo.lock` tidak berubah, jadi graf dependensi sama. `desktop/Cargo.lock`: tidak disentuh; konduktor memeriksa saat integrasi apakah perlu relock (diperkirakan tidak).

## 3. Status per kemampuan

Dua kolom: status kode, dan status uji menurut taksonomi plan (`lulus` / `gagal` / `terblokir-manusia (H-n)` / `belum dikerjakan`).

| Kemampuan | Status kode | Status uji |
|---|---|---|
| Logika murni: laporan K-LAPORAN (JSON + kode keluar), tulis atomik, `names_match`, `verify_delivery` (berkas ada, isi sama, di SUBFOLDER root), `source_intact`, `quartz_to_norm` (galat <= 1 px), `cocoa_to_quartz`, `motion_steps`, putusan Escape `judge_cancel` (cancel manusia: lulus hanya bila tombol kiri masih ditekan saat callback akhir sesi dan Escape tercatat; `inject-cancel`: urutan cap waktu pekerja plus syarat tombol-masih-ditekan yang sama), dan aturan putusan per percobaan per mode `judge_trial` (fungsi murni) | ada, teruji unit | `lulus` (tes unit `drag::tests` dan tes example, tanpa izin); HANYA masukan buatan tes, bukan bukti perilaku GUI, Escape nyata, atau callback AppKit |
| Validasi parser probe (`--timeout`, `--watchdog`, `--name-prefix`; `abort-mid` menolak `--timeout` < `--watchdog` + 10 s) | ada, teruji | `lulus` (tes example `drag_probe`, tanpa izin) |
| Pembaca daftar berkas pada pasteboard BERNAMA unik (tipe `public.file-url`, `changeCount` tidak berubah oleh pembacaan, pasteboard kosong = tanpa berkas) | ada, teruji | `lulus`, cakupan HANYA pasteboard bernama buatan tes, bukan pasteboard drag |
| Langkah 1: baca pasteboard drag (`NSPasteboardNameDrag`) saat drag Finder berlangsung, tanpa mengganggu drag | terkompilasi, belum dijalankan (mode `read`) | `terblokir-manusia (H-4)` |
| Langkah 2: file promise dari jendela bantu ke subfolder Finder | terkompilasi, belum dijalankan (mode `promise`) | `terblokir-manusia (H-4)` |
| Langkah 3: drag dimulai, digerakkan, dijatuhkan seluruhnya oleh injektor WS-20 (tujuan zona drop sendiri, lalu Finder) | terkompilasi, belum dijalankan (mode `inject`; Finder = `inject-finder` di skrip) | `terblokir-manusia (H-1a, H-1b, H-4)` |
| Escape oleh manusia membatalkan | terkompilasi, belum dijalankan (mode `cancel`) | `terblokir-manusia (H-4)` |
| Escape injeksi membatalkan | terkompilasi, belum dijalankan (mode `inject-cancel`) | `terblokir-manusia (H-1a, H-1b, H-4)` |
| Injektor berhenti di tengah gesture (tombol dilepas watchdog) | terkompilasi, belum dijalankan (mode `abort-mid`) | `terblokir-manusia (H-1a, H-1b, H-4)` |
| Sumber utuh (tidak diubah/dipindah/dihapus) | pemeriksa `source_intact` teruji; pemanggilan di probe belum dijalankan | pemeriksa: `lulus`; keadaan nyata saat drag: `terblokir-manusia (H-4)` |
| Port drag produk | tidak ada (`Drag::new()` tetap `Unsupported`; tes `skeleton_is_unsupported` tetap) | `belum dikerjakan` |

Bukti tanpa izin (dijalankan Opus lewat `jalankan-aman.sh` di macOS 27.3):
- `cargo build --locked --manifest-path platform/macos/Cargo.toml --example drag_probe`: lulus.
- `cargo test --locked --manifest-path platform/macos/Cargo.toml --lib drag -- --test-threads=1`: 15 lulus pada putaran awal (12 `drag::tests` + 3 tes input yang namanya memuat "drag"); jumlah tes bertambah pada perbaikan putaran 1 (tes `judge_cancel` dan `judge_trial` per mode), setelah perbaikan putaran 1: `--lib drag` 15 lulus, `--example drag_probe` 14 lulus (8 `judge_trial_*`, jalur sinyal tiruan, mask sinyal); uji mutasi pada salinan: 13/13 mutan terbunuh (rincian di laporan WS-75). Tes pasteboard bernama mencetak `sandbox_extension_consume failed: 1 (Operation not permitted)` ke stderr; dicatat, tidak menggagalkan.
- `cargo test --locked ... --example drag_probe`: 4 lulus (Opus; parser argumen). Seluruh `--lib`: 141/141 (Sonnet-A); clippy `-D warnings` dan `cargo fmt --check` bersih. `Cargo.toml`/`Cargo.lock` tidak berubah lagi sesudah perbaikan putaran 1.
- Semua itu membuktikan logika murni dan jalur baca pasteboard bernama. TIDAK membuktikan satu pun perilaku drag nyata.

## 4. Desain probe

Berkas: `platform/macos/examples/drag_probe.rs` (probe), `platform/macos/src/drag.rs` (bantuan: `DragSourceView`, `DropZoneView`, `Report`, fungsi murni), `platform/macos/examples/drag_probe_h4.sh` (skrip manusia).

### CLI

```
drag_probe [--self-test] <mode> [--trials N=10] [--report f] [--timeout s] [--expect a,b]
           [--dest-root d] [--drop self|cursor|x,y] [--watchdog s=3] [--workdir d]
           [--name-prefix p] | --help
```

Batas nilai (kode): `--trials` 1..100; `--timeout` 1..600 detik (bawaan 60 untuk mode manusia, 20 untuk `inject` dan `inject-cancel`); `--watchdog` 0.5..30. Bawaan `--report` = `<workdir>/<mode>.json`. `--name-prefix` mengganti awalan nama aksi (bawaan = nama mode).

Aturan timeout `abort-mid`: `--timeout` eksplisit harus >= `--watchdog` + 10 s, kalau tidak parser menolak (keluar 2). Tanpa `--timeout`, bawaan = max(20, watchdog + 20) detik (watchdog 3 -> 23 s; watchdog 30 -> 50 s).

| Mode | Langkah plan | Perilaku dan kriteria pass satu percobaan |
|---|---|---|
| `read` | 1 | Manusia menyeret berkas dari Finder (tahan klik kiri). Pass bila saat tombol kiri ditahan (`NSEvent.pressedMouseButtons`) `changeCount` pasteboard drag berubah dan URL berkas terbaca (cocok `--expect` bila ada, semua ada di disk). Fail bila batas waktu; detail memuat tipe pasteboard terakhir. |
| `promise` | 2 | Manusia menyeret jendela biru ke folder Finder. Pass bila sesi berakhir dengan operasi != 0, promise ditulis, isi sama, sumber utuh, dan (dengan `--dest-root`) jalurnya di subfolder root. |
| `inject` | 3 | Thread pekerja memakai `inject::Sink` WS-20: `MoveTo` ke pusat jendela sumber, `Down(Button 1)`, `Motion` <= 10 px tiap 12 ms ke tujuan, gerak 1 px bolak-balik (8 kali), `Up`. Tujuan: `--drop self` (bawaan; zona hijau di proses sama, promise diterima `NSFilePromiseReceiver` ke `tNN/dest/sub-pilihan`), `--drop cursor` (kursor diambil sekali setelah hitung mundur 8 detik; untuk Finder), `--drop x,y` (koordinat Quartz). Pass = kriteria `promise` + zona drop menerima tanpa galat + tombol tidak tersangkut. |
| `cancel` | 5 | Manusia menyeret, menahan, Manusia menekan Escape SAMBIL TETAP MENAHAN klik kiri, menunggu drag batal/slide-back selesai, baru melepas. Pass = kriteria Escape di bawah + operasi 0, promise tidak pernah diminta/ditulis, sumber utuh. |
| `inject-cancel` | 5 | Seperti `inject` sampai gerak ke titik tengah (masih di jendela sumber), tunggu sesi mulai, Escape (HID 0x29) diinjeksi dan ditahan 120 ms; tombol DITAHAN sampai sesi berakhir (maks 1,5 s) + 300 ms, baru dilepas. Kriteria: urutan cap waktu pekerja + syarat tombol-masih-ditekan yang sama (bawah). |
| `abort-mid` | 5 | Gerak ke titik tengah, tunggu sesi mulai, injektor berhenti `--watchdog` detik tanpa event, lalu `release_all`. Pass = sesi berakhir, tak ada berkas jatuh, tombol tidak tersangkut. Detail mencatat apakah sesi berakhir sendiri selama tahan dan jumlah `moved`. |

**Kriteria lulus Escape (`cancel`, `inject-cancel`).** Keadaan diambil TEPAT di dalam callback `draggingSession:endedAtPoint:operation:` (dicatat di `SourceLog`: `NSEvent.pressedMouseButtons` dan keadaan tombol Escape saat callback), bukan hanya dari cuplikan timer 20 ms; urutan callback terhadap animasi slide-back belum terbukti, dan aturan ini MENGANDALKAN callback dipanggil sebelum tombol dilepas (belum terbukti; bila AppKit menunda callback sampai mouseUp, lihat aturan `inkonklusif` di 7.8). Aturan:
- `cancel` (manusia): LULUS hanya bila tombol kiri MASIH ditekan saat callback DAN Escape tercatat (cuplikan 20 ms sebelum sesi berakhir ATAU keadaan tombol Escape saat callback), plus operasi 0, tanpa promise tertulis, sumber utuh. Tidak bergantung pada urutan animasi slide-back. Melepas klik dulu (tombol tak ditekan saat callback) = fail, sekalipun operasi 0.
- `inject-cancel`: cap waktu Escape dari pekerja (dicatat tepat sebelum `Down` Escape; harus <= saat sesi berakhir, batas sama dihitung sebelum) + syarat tombol-masih-ditekan saat callback yang sama, plus operasi 0, tanpa promise, sumber utuh. Kedua mode dievaluasi `drag::judge_cancel(esc, esc_at_end, buttons_at_end, ended)`; waktu pelepasan tombol tidak dipakai lagi.
- Detail memuat keadaan saat akhir, mis. "tombol_saat_akhir=Some(1), escape_saat_akhir=Some(true), escape_dicuplik=sebelum/saat akhir".
- Aturan putusan per percobaan (operasi, berkas tertulis atau tidak, `verify_delivery`, sumber utuh, tombol tertahan, galat gesture) kini berada di fungsi murni `judge_trial` yang dites per mode. Itu "teruji unit" (masukan buatan), BUKAN bukti perilaku GUI.
- Keterbatasan: cuplikan 20 ms dapat melewatkan ketukan Escape sangat singkat (ditutup sebagian oleh pembacaan keadaan Escape di callback; tahan Escape ±0,5 s); tidak terbukti apakah `CGEventSourceKeyState` mencerminkan Escape injeksi HID (injeksi memakai cap pekerja); tidak terbukti bahwa `pressedMouseButtons` di callback mencerminkan tombol sebenarnya pada semua versi macOS.

**Koordinat.** Konversi Cocoa↔Quartz memakai layar primer (`NSScreen.screens[0]`) sebagai acuan tinggi, bukan `mainScreen` (layar jendela key), sesuai asal koordinat keduanya.

**Gesture yang dihentikan di tengah.** Bila gesture `inject` terhenti sebelum tujuan (batas waktu, galat, atau panic di thread gesture yang ditangkap `catch_unwind`), injektor lebih dulu membatalkan drag (Escape atau kembali ke jendela sumber) baru melepas tombol, agar promise tidak jatuh di Desktop atau jendela lain; percobaan tetap dicatat fail. Pada SIGTERM/SIGINT/SIGHUP tombol dilepas di posisi saat itu tanpa Escape (`release_all` dari thread sinyal; injektor menolak event baru setelah `SHUTDOWN`), lalu proses langsung keluar. Promise tidak dapat ditulis karena sumbernya sudah mati. (Perilaku kode, belum dijalankan.)

`inject-finder` BUKAN mode probe; itu label skrip H-4 untuk `inject --name-prefix inject-finder --drop cursor --dest-root <folder>`. Laporannya `inject-finder.json`, bidang `mode` di dalamnya `inject`, aksinya bernama `inject-finder-NN`; aksi `inject-NN` hanya dari run `--drop self`.

### Laporan K-LAPORAN

JSON `{"version":1,"mode":"<mode>","actions":[{"name","status","detail"}]}`, ditulis ke `<berkas>.tmp` lalu di-rename (atomik). Satu aksi per percobaan, nama `<awalan>-NN` (awalan = nama mode, atau `--name-prefix`; NN = 01..). Aksi khusus `preflight` (mode injeksi, sebelum jendela apa pun): `can_post()` salah, `Sink::arm` gagal, atau tak ada monitor. Izin hilang = `skip`, atau `fail` bila `TETITUTS_REQUIRE_TCC=1` (skrip H-4 selalu menyetelnya); tanpa percobaan, jadi bukan lulus palsu. Aksi `release-final` (fail) bila tombol masih tertahan di akhir.

Kode keluar probe: 0 semua lulus; 1 ada fail; 2 argumen/prasyarat salah; 3 laporan gagal ditulis; 4 tidak konklusif (ada skip atau tanpa aksi).

### Perhitungan 9 dari 10

Probe sendiri tidak menerapkan ambang; ia hanya melapor per percobaan. Ambang diterapkan skrip H-4 (konvensi skrip, selaras kriteria plan): nomor percobaan harus lengkap dan unik sesuai `--trials`; pass dihitung hanya dari aksi percobaan; ambang = ceil(0,9 x N) untuk `read`, `promise`, `inject`, `inject-finder` (9 dari 10 bila N=10) dan tanpa skip; `cancel` dan `inject-cancel` = SEMUA percobaan; `abort-mid` = informasi (tidak memengaruhi kode keluar skrip), KECUALI aksi `release-final` yang gagal (tombol tersangkut) menggagalkan ringkasan di SEMUA mode. Adanya aksi `preflight` = mode itu tidak lulus.

### Pengaman tombol (injektor)

- Pekerja gesture selalu memanggil `release_all` di akhir: sukses, galat, panic (ditangkap `catch_unwind`), atau dihentikan batas waktu.
- Hook panic (`install_panic_hook`) melepas tombol, termasuk bila mutex `Sink` poisoned (isi tetap dipakai); bila kunci sedang dipegang thread lain, ia mencoba ulang `try_lock` tiap 1 ms sampai 50 kali (kunci hanya dipegang selama satu pengiriman event). Tanpa jalur cadangan atomik: panic DI DALAM pengiriman pada thread pemegang kunci tidak bisa melepas dari hook (thread pekerja tetap tertolong `catch_unwind` + `release_all`). Tidak ada klaim bahwa pelepasan pasti terjadi di thread mana pun (mis. abort pada callback blok ObjC tidak dijamin tertolong).
- SIGTERM/SIGINT/SIGHUP ditangani thread khusus (sinyal diblokir di semua thread lain): menghentikan pekerja, `release_all`, lalu keluar. Quit aplikasi (`NSApplicationWillTerminateNotification`) juga memanggil `release_all`. Hanya SIGKILL yang tidak tertangani.
- Batas waktu per percobaan menyetel flag stop; pekerja berhenti dan melepas tombol sendiri. `finish` memastikan `cleanup_pending()` kosong dan mencatat `release-final` fail bila tidak.
- Hanya mode injeksi (`inject`, `inject-cancel`, `abort-mid`) menunggu bila tombol kiri sedang ditekan (`pressed_left`) sebelum memulai tiap percobaan; bila tertahan > 15 detik, percobaan itu dicatat fail ("tombol kiri tertahan > 15 s sebelum percobaan"). Setelah percobaan, tombol masih tertahan = fail. Mode manusia (`read`, `promise`, `cancel`) tidak memeriksa ini. (Penolakan per percobaan, bukan penolakan memulai seluruh proses.)
- Timer 20 ms di `NSRunLoopCommonModes` menggerakkan mesin keadaan, sehingga probe tidak menggantung selama sesi drag.

### Batasan yang diketahui: tombol tersangkut

Hanya SIGKILL (mis. `pkill -9`, `kill -9`) yang tidak dapat ditangkap; bila proses mati saat tombol injeksi ditahan, tombol logis macOS bisa tersangkut sampai klik manual. SIGTERM/SIGINT/SIGHUP dan Quit aplikasi melepas tombol (kode; belum dijalankan). Memulihkan: klik kiri sekali dengan mouse/trackpad fisik. Bila proses probe masih hidup: dari terminal lain `pkill -f "$HOME/Applications/Tetituts-dev/Tetituts.app/Contents/MacOS/tetituts-desktop"` (SIGTERM, tanpa `-9`; dengan `TETITUTS_DEV_HOME` ganti jalurnya), lalu klik kiri bila perlu. Untuk port produk diperlukan watchdog pelepasan yang tahan crash sesi (WS-20 `finish_cleanup`/lease).

## 5. Batasan dan risiko teknis

Semua butir di bawah berasal dari dokumentasi/header AppKit dan pembacaan kode, BUKAN dari eksekusi (probe belum pernah dijalankan GUI).

1. `beginDraggingSessionWithItems:event:source:` memerlukan NSEvent mouse dan dipanggil dari penanganan event; sesi tidak bisa dimulai dari kode murni. Langkah 3 bergantung pada event injeksi benar-benar sampai ke `mouseDragged:` jendela sumber (jendela di bawah kursor, `acceptsFirstMouse` true, level floating). NSEvent sintetis tidak dipakai (tanpa tombol fisik nyata, sesi diperkirakan batal segera).
2. Sesi drag sistem melacak keadaan tombol di window server. Event CGEvent tap HID (tap 0) diharapkan memperbaruinya, tetapi tidak dijamin untuk tujuan di proses lain (Finder) tanpa gerak mouse cukup; probe memberi gerak 1 px dan dwell sebelum `Up`. Tidak diketahui apakah `kCGMouseEventDeltaX/Y` dan tipe `*MouseDragged` cukup.
3. Pembatasan privasi pasteboard macOS 15+ untuk app latar belakang tidak diketahui memengaruhi pembacaan pasteboard drag; `accessBehavior` sengaja tidak dipanggil (hanya ada di macOS baru).
4. File promise: Finder dapat mengganti nama bila bentrok ("nama 2.txt"); `verify_delivery` memeriksa isi dan subfolder, bukan nama persis. Kode spike menyetel antrean pribadi lewat `operationQueueForFilePromiseProvider` (belum dijalankan; belum terbukti penulisan promise memang tidak di thread utama), jadi log memakai Mutex.
5. `endedAtPoint:operation:` dengan operasi 0 berarti "dibatalkan/tanpa drop" dan tidak membedakan Escape dari melepas di tempat tak sah; pembeda adalah keadaan tombol/Escape di dalam callback dan urutan cap waktu (`judge_cancel`, `judge_trial`, bagian 4). Escape injeksi dikirim di titik tengah dalam jendela sumber, bukan di atas Finder.
6. `--drop cursor`: titik jatuh diambil sekali; jendela Finder tidak boleh bergeser selama 10 percobaan. Titik jatuh di dalam jendela sumber ditolak (mode `inject`).
7. Izin: probe tidak memakai tap capture (hanya posting event dan membaca pasteboard/mouse global), jadi Accessibility/Post Event diperkirakan cukup untuk mode injeksi; Input Monitoring tetap diberikan menurut H-1b plan. Pembacaan `pressedMouseButtons` global tidak butuh izin.
8. Tombol tersangkut hanya pada SIGKILL (bagian 4).

## 6. Usulan port drag (BUKAN kontrak berlaku)

Hanya diajukan lewat prosedur perubahan kontrak sebelum WS-76, dan HANYA bila keputusan menjadi "lanjut". Bentuk final ditentukan penjaga kontrak di batas G-4/G-5. Sketsa aditif, selaras gaya `src/ports.rs` (trait `Send`, galat `io::Result`, konvensi galat bersama, kemampuan statis untuk `Hello.caps`), di balik `experimental.drag_native` (bawaan mati, `src/engine/api.rs`).

Yang sudah ada dan dipakai tanpa perubahan: `Caps::DRAG_SOURCE`/`Caps::DRAG_TARGET` (`src/proto.rs`), `Purpose::Drag`, `Message::DragBegin { offer }`, `Message::DragEnd { offer, dropped }` (K-2), dan `Experimental.drag_native`. Yang diusulkan hanya trait adaptor dan bidang `Adapters`.

```rust
/// Port drag native (usulan). Bidang `Adapters.drag: Option<Box<dyn DragBackend>>`
/// (`None` = tanpa drag; aditif, tidak mengubah bidang lain).
pub trait DragBackend: Send {
    /// Statis untuk `Hello.caps`: DRAG_SOURCE bila bisa membaca muatan drag lokal,
    /// DRAG_TARGET bila bisa memulai drag native. Hanya berubah saat inisialisasi.
    fn caps(&self) -> DragCaps;

    /// SUMBER. Mulai memantau gesture drag lokal. Saat gesture berkas keluar tepi,
    /// kirim `DragEvent::Begin` dengan daftar berkas (dibaca tanpa mengganggu drag);
    /// akhir gesture dikirim `DragEvent::End`.
    fn watch(&mut self, events: SyncSender<DragEvent>) -> io::Result<()>;

    /// TUJUAN. Mulai sesi drag native selama tombol fisik di sumber masih ditahan,
    /// dari event sintetis dalam satu gesture. Berkas belum ada: tiap item adalah promise.
    fn begin(&mut self, gesture: u64, items: &[PromiseItem]) -> io::Result<()>;

    /// TUJUAN. Penyelesaian promise: OS sudah menyebut jalur tujuan
    /// (`DragEvent::PromiseDest`); engine memulai transfer ke jalur itu lalu melapor hasilnya.
    /// Adaptor menahan penulisan promise OS sampai dipanggil.
    fn finish_promise(&mut self, promise: PromiseId, result: io::Result<()>) -> io::Result<()>;

    /// Pembatalan: Escape, tombol dilepas di tengah, koneksi putus, izin dicabut.
    /// Idempoten; tidak meninggalkan berkas parsial; melepas keadaan drag/tombol.
    fn cancel(&mut self, gesture: u64, why: CancelReason) -> io::Result<()>;
}

pub struct DragCaps { pub source: bool, pub target: bool }
pub struct PromiseItem { pub id: PromiseId, pub name: String, pub size: u64 }
pub struct PromiseId(pub u32);

pub enum DragEvent {
    /// SUMBER: gesture keluar tepi; muatan terbaca.
    Begin { gesture: u64, paths: Vec<PathBuf> },
    /// SUMBER atau TUJUAN: gesture selesai. `dropped` = true bila ada drop sah.
    End { gesture: u64, dropped: bool },
    /// TUJUAN: OS meminta promise ditulis ke `dest` (jalur di subfolder pilihan pengguna).
    PromiseDest { gesture: u64, promise: PromiseId, dest: PathBuf },
    /// Dibatalkan di sisi OS (mis. Escape manusia di tujuan).
    Cancelled { gesture: u64, why: CancelReason },
}

pub enum CancelReason { Escape, ReleasedOutside, Disconnected, PermissionRevoked, Superseded }
```

Catatan desain:
- Pemetaan ke bukti spike: `DragEvent::Begin` = pembaca pasteboard drag (langkah 1); `begin`/`PromiseDest`/`finish_promise` = `NSFilePromiseProvider` + `writePromiseToURL` (langkah 2; di spike penulisan menyalin berkas lokal, di produk menunggu transfer terverifikasi); `End`/`Cancelled` = `endedAtPoint:operation:`; `cancel` = pelepasan tombol/Escape.
- Satu gesture, satu tujuan, satu persetujuan (GF-DRAG.7): `gesture` mengikat `DragBegin`/`DragEnd` dan mencegah transfer ganda; pemeriksaan izin dan ikatan dilakukan engine, bukan adaptor.
- Mac: kode spike menyetel antrean pribadi lewat `operationQueueForFilePromiseProvider` (belum dijalankan; bagian 5.4); `finish_promise` harus aman dipanggil dari thread lain.
- WAJIB (keamanan, nama berasal dari peer jarak jauh): `PromiseItem.name` disanitasi SEBELUM diberikan ke OS: hanya basename; tolak `/`, `\`, `..`, `.`, NUL, nama kosong, dan karakter kontrol; batasi panjang (mis. 255 byte UTF-8). Jalur tujuan yang dilaporkan OS (`PromiseDest.dest`) diverifikasi berada di folder tujuan sebelum ditulisi, memakai pola `verify_delivery` (canonicalize + `strip_prefix`).
- Konvensi galat: `Unsupported` (tanpa backend), `PermissionDenied` (izin posting/Accessibility), `InvalidInput`, `Other`.
- Bukan bagian usulan ini: bendera pengecualian tahan di `router`, alur `DragBegin`/`DragEnd` di `engine/sharing.rs` (itu WS-76).

## 7. Langkah manusia H-4 (persis)

Semua dari root repo, di Terminal biasa (bukan lewat agen). Selama mode injeksi jangan sentuh mouse/trackpad.

### 7.1 Prasyarat H-1a (identitas signing; perintah dari `desktop/packaging/README.md`)

```sh
desktop/packaging/create-dev-identity.sh --dry-run   # lihat dulu
desktop/packaging/create-dev-identity.sh             # ketik password login Mac; setujui dialog trust; Keychain: Always Allow
desktop/packaging/create-dev-identity.sh --check && echo siap
security find-identity -v -p codesigning             # harus memuat "Tetituts Local Dev"
```

### 7.2 Prasyarat H-1b (bundel bertanda tangan dan izin)

Izin melekat pada pengenal bundel `local.tetituts.desktop` + identitas signing, jadi bundel probe yang dipasang nanti dengan identitas yang sama mewarisinya. Dua jalur:

- Ringkas: jalankan skrip H-4 (7.3). Ia memasang bundel probe lalu berhenti dan meminta Anda memberi izin sebelum Enter.
- Terpisah dulu (README packaging, setelah WS-01 ada biner uji-diri):
  ```sh
  sh desktop/packaging/install-dev.sh platform/macos/target/debug/tetituts-selftest \
    --identity "Tetituts Local Dev" --replace
  open -n -W ~/Applications/Tetituts-dev/Tetituts.app --args request
  ```

Di Pengaturan Sistem > Privasi & Keamanan aktifkan `~/Applications/Tetituts-dev/Tetituts.app` di **Aksesibilitas** dan **Pemantauan Input** (bila belum ada di daftar: tombol **+**, pilih bundel). Peluncuran pertama bertanda tangan dapat memunculkan dialog Keychain: **Always Allow**. Jaringan Lokal dan Bluetooth tidak dibutuhkan probe. Untuk mode injeksi, Aksesibilitas (Post Event) yang dipakai kode; tanpa izin, mode itu melapor `preflight` fail.

### 7.3 Jalankan

```sh
platform/macos/examples/drag_probe_h4.sh [--replace] [--identity <nama>] [--trials N]
                                         [--modes a,b,...] [--out <folder>] [--skip-build]
```

- Tanpa `--replace` skrip menolak bila `~/Applications/Tetituts-dev/Tetituts.app` sudah ada. Dengan `--replace`: menolak bila bundel sedang berjalan, mencadangkan bundel lama dengan `ditto` ke `<dev-home>/backup/Tetituts.app.<waktu>`, dan mencetak perintah pemulihan.
- `--modes` subset berurutan dari `read,promise,inject,inject-finder,cancel,inject-cancel,abort-mid` (bawaan: semuanya, urutan itu). `--trials` 1..100 (bawaan 10). `--out` bawaan `$HOME/tetituts-drag-h4-<waktu>`.
- Urutan skrip: cek identitas (`create-dev-identity.sh --name <nama> --check`; gagal = lakukan H-1a), `cargo build --manifest-path platform/macos/Cargo.toml --example drag_probe` (kecuali `--skip-build`), cadangkan bila perlu, `install-dev.sh platform/macos/target/debug/examples/drag_probe --identity <nama> [--replace]`, jeda untuk izin (Enter), lalu tiap mode lewat `open -n -W --env TETITUTS_REQUIRE_TCC=1 Tetituts.app --args <mode> --trials N --report <out>/<nama>.json --workdir <out>/work-<nama> ...`.

### 7.4 Apa yang dilakukan manusia per mode (10 percobaan)

| Mode (laporan) | Yang dilakukan |
|---|---|
| `read` (`read.json`) | Finder membuka `<out>/read-files` (a.txt, b.txt, c.txt) dan `<out>/dest-root`. Tiap percobaan: pilih ketiga berkas, tahan Option dan klik kiri agar Finder menyalin, seret ke subfolder percobaan itu (`dest-root/read-01` untuk percobaan 1, `read-02` untuk percobaan 2, dst; sudah disiapkan skrip, agar Finder tidak memunculkan dialog "ganti berkas"), lepas klik lalu Option. Probe dijalankan dengan `--expect a.txt,b.txt,c.txt`. Setelah 10 percobaan skrip bertanya apakah semua drag Finder tetap normal (berkas tersalin); jawaban ditulis ke `<out>/manual.txt`. |
| `promise` (`promise.json`) | Jendela biru muncul. Tiap percobaan seret jendela biru ke subfolder (`sub-a` atau `sub-b`) di Finder `dest-root`. Dijalankan dengan `--dest-root <out>/dest-root`. |
| `inject` (`inject.json`) | Jangan sentuh mouse. Injektor menekan, menyeret ke zona hijau (`--drop self`), melepas. |
| `inject-finder` (`inject-finder.json`) | Letakkan jendela Finder `dest-root` di sisi kanan layar dengan `sub-a` terlihat. Setelah Enter ada hitung mundur 8 detik: taruh kursor DI ATAS `sub-a`, lalu lepas mouse. Jangan geser jendela selama 10 percobaan. Dijalankan dengan `inject --name-prefix inject-finder --drop cursor --dest-root <out>/dest-root`; aksi bernama `inject-finder-NN`. |
| `cancel` (`cancel.json`) | Tiap percobaan: seret jendela biru, TAHAN klik kiri, tekan Escape (tahan ±0,5 s) SAMBIL TETAP MENAHAN klik kiri, tunggu drag batal/slide-back selesai, BARU lepas klik. Lulus hanya bila tombol masih ditekan saat drag berakhir dan Escape tercatat; melepas klik lebih dulu = fail. Tidak boleh ada berkas jatuh. Setelah semua percobaan skrip bertanya apakah ikon meluncur kembali sebelum klik dilepas; dicatat `cancel: batal sebelum lepas = y|N`. |
| `inject-cancel` (`inject-cancel.json`) | Jangan sentuh mouse/keyboard, tetapi AMATI ikon drag; Escape diinjeksi, tombol ditahan sampai sesi berakhir. Setelah semua percobaan skrip bertanya apakah ikon meluncur kembali SEGERA setelah Escape, SEBELUM injektor melepas tombol (±1,8 s kemudian); dicatat `inject-cancel: batal sebelum lepas = y|N`. |
| `abort-mid` (`abort-mid.json`) | Jangan sentuh mouse; tombol ditahan beberapa detik tanpa event (`--watchdog 3`, batas waktu bawaan 23 s), lalu dilepas watchdog. |

### 7.5 Hasil dan cara menghitung

Laporan JSON per mode ada di `<out>/<nama>.json`; log tiap percobaan juga ke stderr. Skrip mencetak RINGKASAN di akhir (pass/fail/skip per mode, ambang, ya/tidak) dan keluar 0 bila semua ambang terpenuhi, 1 bila tidak, 2 bila argumen/prasyarat salah. Nama aksi: `<mode>-NN`, kecuali `inject-finder-NN` untuk `inject-finder.json`. Hitung manual dari berkas laporan: jumlah aksi `status=="pass"` yang namanya bukan `preflight`, dibagi jumlah aksi bukan `preflight`. Skip atau `preflight` = tidak konklusif, bukan lulus. Tanggapan manual (`manual.txt`) dibaca terpisah: tiap baris `<kunci> = y|N`; skrip menormalkan jawaban (y, ya, yes dengan huruf besar/kecil apa pun → `y`; lainnya, termasuk Enter kosong dan Ctrl-D → `N`).

### 7.6 Memulihkan dan melepas tombol

- Bundel semula: perintah yang dicetak skrip saat `--replace`: `sh desktop/packaging/install-dev.sh "<dev-home>/backup/Tetituts.app.<waktu>" --replace`. Bila tidak ada bundel sebelumnya, bundel probe boleh dibiarkan; menghapusnya: `rm -rf ~/Applications/Tetituts-dev` (README packaging).
- Skrip dihentikan Ctrl-C: ia mencetak `pkill -f "<app>/Contents/MacOS/tetituts-desktop"` (SIGTERM, aman: probe melepas tombol saat SIGTERM/SIGINT/SIGHUP dan Quit aplikasi) dan mengingatkan klik kiri manual. Jangan pakai `-9`.
- Tombol tersangkut (praktis hanya setelah SIGKILL): klik kiri sekali (bagian 4).
- Mencabut izin: `tccutil reset Accessibility local.tetituts.desktop` (dan `ListenEvent`, `PostEvent`), sesuai README.

### 7.7 Tabel hasil (isi saat H-4)

Isi `P` (pass) atau `F` (fail) per percobaan; jumlah pass di kolom terakhir. Versi macOS/build/Finder: ______.

| Langkah (mode) | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | Jumlah pass | Ambang | Lulus? |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 `read` | | | | | | | | | | | /10 | >= 9 | |
| 2 `promise` (subfolder Finder) | | | | | | | | | | | /10 | >= 9 | |
| 3 `inject` (zona drop) | | | | | | | | | | | /10 | >= 9 | |
| 3b `inject-finder` (Finder, `inject-finder-NN`) | | | | | | | | | | | /10 | >= 9 | |
| 5a `cancel` (Escape manusia) | | | | | | | | | | | /10 | 10 | |
| 5b `inject-cancel` (Escape injeksi) | | | | | | | | | | | /10 | 10 | |
| 5c `abort-mid` | | | | | | | | | | | /10 | informasi | |
| Drag Finder tetap normal (manual, `read`) | y / n | | | | | | | | | | | y | |
| Berkas di tempat salah / sisa parsial / tombol tersangkut | | | | | | | | | | | jumlah | 0 | |

### 7.8 Aturan keputusan

- **Lanjut** (L-18 = `lulus`, WS-76 dapat dibuka setelah port disetujui) hanya bila kelima kriteria bagian 8 terpenuhi dan tabel di atas memenuhi ambangnya, dengan nol berkas di tempat salah dan nol tombol tersangkut.
- **Berhenti** (L-18 = `gagal` dengan catatan bukti) bila ada kriteria yang tidak terpenuhi pada percobaan yang konklusif, atau batas OS terbukti; dampak seperti bagian 1.
- **Inkonklusif karena waktu callback:** bila `cancel` atau `inject-cancel` gagal *seragam* (semua percobaan fail) dengan alasan "tombol kiri sudah dilepas saat sesi berakhir", DAN jawaban manual MILIK MODE ITU SENDIRI di `manual.txt` adalah `y` (`cancel: batal sebelum lepas = y` untuk `cancel`; `inject-cancel: batal sebelum lepas = y` untuk `inject-cancel`, yaitu ikon meluncur kembali segera setelah Escape injeksi, sebelum injektor melepas tombol), hasil mode itu `inkonklusif` (artefak waktu callback AppKit), BUKAN "Escape gagal". Jawaban satu mode TIDAK berlaku untuk mode lain: jawaban `cancel` (Escape manusia) tidak membuktikan Escape injeksi, sebab Escape injeksi yang tidak berpengaruh juga berakhir dengan tombol dilepas injektor dan alasan gagal yang sama. Tanpa jawaban `y` milik mode itu, kegagalan seragam tetap dihitung fail. Bila inkonklusif, kriteria 4 untuk mode itu dinilai dari jawaban manualnya ditambah operasi 0 tanpa berkas tertulis dan sumber utuh pada semua percobaan, dengan catatan di tabel 7.7. Ringkasan skrip menandai kasus ini per mode.
- Tidak konklusif (preflight, skip, H-4 sebagian): L-18 tetap `terblokir-manusia (H-4)`, keputusan tetap "berhenti (bawaan)".
- Hasil H-4 diisi ke dokumen ini (tabel 7.7, versi macOS, batasan yang ditemukan) sebelum keputusan diubah.

## 8. Kriteria terima plan dan peta ke probe

| # | Kriteria terima (plan WS-75) | Mode / aksi probe | Ambang skrip |
|---|---|---|---|
| 1 | Daftar berkas terbaca >= 9 dari 10 percobaan | `read` -> `read-01`..`read-10` | >= 9 pass |
| 2 | Drag native berakhir dengan berkas di subfolder pilihan | `promise` (`promise-NN`, `--dest-root`), dan `inject-finder` (`inject-finder-NN`, `--dest-root`) | >= 9 pass; `verify_delivery` memastikan subfolder dan isi |
| 3 | Langkah 3 (gesture seluruhnya oleh injektor) >= 9 dari 10 | `inject` (zona drop, `inject-NN`) dan `inject-finder` (`inject-finder-NN`) | >= 9 pass |
| 4 | Escape membatalkan tanpa sisa | `cancel` (manusia), `inject-cancel` (`inject-cancel-NN`); `abort-mid` untuk perilaku saat injektor berhenti | semua percobaan pass menurut `judge_trial`/`judge_cancel` (cancel: tombol masih ditekan saat callback + Escape tercatat + operasi 0; inject-cancel: urutan cap waktu pekerja + syarat yang sama); `abort-mid` informasi |
| 5 | Sumber tetap utuh | diperiksa `source_intact` di tiap percobaan semua mode (gagal = percobaan fail) | semua percobaan |

## 9. Temuan atas kode/skrip dan status perbaikannya

Temuan review pertama dokumen ini; perbaikan putaran 1 dilakukan Sonnet-A (diverifikasi Opus: tes lulus, bukan perilaku GUI; probe tetap belum dijalankan).

1. **Pembuktian Escape lemah: DIPERBAIKI di kode (hanya tes unit, belum GUI).** Dulu pass = operasi 0 tanpa promise, yang juga terjadi bila tombol dilepas di jendela sumber tanpa Escape berpengaruh. Putaran 1 memakai urutan cap waktu; review menemukan putusan itu bergantung pada waktu callback AppKit yang belum terbukti dan bisa terbalik. Putaran 2: keadaan tombol/Escape diambil di dalam callback; cancel manusia lulus hanya bila tombol masih ditekan saat callback dan Escape tercatat; aturan per percobaan di `judge_trial` (teruji unit). Sisa batasan: belum ada bukti GUI; `CGEventSourceKeyState` belum terbukti mencerminkan Escape injeksi (bagian 4).
2. **Watchdog `abort-mid` vs timeout: DIPERBAIKI.** Parser menolak `--timeout` < `--watchdog` + 10 s; bawaan max(20, watchdog + 20) detik (bagian 4).
3. **Penolakan mulai bila tombol ditekan: terdokumentasi.** Perilaku tidak diubah: hanya mode injeksi, per percobaan, fail setelah 15 detik (bagian 4).
4. **`inject-finder`: aksi kini `inject-finder-NN`.** Tetap hanya label skrip (mode probe `inject`, bidang `mode` laporan `inject`); skrip meneruskan `--name-prefix inject-finder`. `--help` probe memuat `--name-prefix` tetapi tidak memuat `inject-finder` sebagai mode.
5. **`drag_probe_h4.sh` menjalankan `cargo build` tanpa `--locked` dan di luar `jalankan-aman.sh`: tetap.** Wajar untuk skrip manusia; di bawah orkestrator tidak boleh dipakai langsung. Perintah verifikasi plan memakai `--locked`.
6. **Putaran 1 hasil review (Opus), perbaikan Sonnet-C/D, tes unit saja:** putusan cancel dipindah ke keadaan di dalam callback (temuan 1); `judge_trial` fungsi murni dengan tes per mode (temuan 2); penanganan SIGTERM/SIGINT/SIGHUP dan Quit (temuan 3); hook panic tahan mutex poisoned/terpegang (temuan 4); acuan layar primer (temuan 5); `release-final` menggagalkan ringkasan di semua mode (temuan 6); gesture terhenti karena batas waktu/galat membatalkan drag sebelum melepas (temuan 7; bukan pada sinyal); klaim antrean pribadi diturunkan dan syarat sanitasi nama ditambah di bagian 6 (temuan 8); instruksi `read` memakai subfolder per percobaan (temuan 9). Semua perilaku drag nyata tetap `terblokir-manusia (H-1a/H-1b/H-4)`; keputusan tetap BERHENTI (bawaan).
7. **Putaran 2 hasil periksa ulang (Opus):** kalimat jalur sinyal di bagian 4 dikoreksi (sinyal melepas tombol tanpa Escape); pemilihan akar `verify_delivery` untuk `inject --drop self` (akar percobaan) dikunci tes (cakupan dilengkapi di putaran 3, butir 8); ketergantungan aturan cancel pada callback sebelum tombol dilepas dinyatakan belum terbukti, aturan `inkonklusif` ditambah di 7.8, dan skrip H-4 menanyakan apakah ikon meluncur kembali sebelum klik dilepas. Tes unit saja; keputusan tetap BERHENTI (bawaan).
8. **Putaran 3 hasil periksa ulang (Opus):** tes `judge_trial_delivery_must_be_in_subfolder_of_root` kini mengunci tiga kasus pemilihan akar `verify_delivery` dengan akar konfigurasi dan akar percobaan BERBEDA: `inject` dengan drop self → akar percobaan; `inject` tanpa drop self → `--dest-root`; `promise` (drop_self=true karena `--drop` bawaan) → `--dest-root`. Mode lain tidak mencapai cabang ini dengan berkas tertulis dan tidak diklaim. Aturan `inkonklusif` 7.8 kini mewajibkan jawaban manual milik mode itu sendiri; skrip H-4 menanyakan `inject-cancel` secara terpisah (operator diminta mengamati ikon), menormalkan jawaban y/N, dan tidak berhenti pada Ctrl-D. Bagian 4 menyebut panic sebagai pemicu Escape sebelum lepas. Tes unit saja; keputusan tetap BERHENTI (bawaan).
