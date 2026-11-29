# Ketidakpastian yang tak dapat ditutup di atas kertas (WS-04 sub-tugas 5)

Untuk tiap ketidakpastian: pertanyaan, **setiap kemungkinan hasil**, bukti bahwa K-3 (`src/ports.rs` setelah perubahan S-C2) **sudah memuat** hasil itu **tanpa perubahan bentuk** (dengan menyebut caps, flag, galat, atau status yang dipakai), dan WS yang menutupnya. Bila ada hasil yang tidak termuat, itu dicatat sebagai usulan (`U-n`, didefinisikan di `docs/kontrak/kecocokan-port.md` bagian 4). Rujukan `T-n` = keterbatasan diterima di dokumen yang sama.

Status bukti: seluruh isi adalah **pengetahuan dokumentasi, belum diverifikasi di perangkat**; satu-satunya mesin yang tersedia adalah satu Mac, dan dokumen ini sendiri tidak menjalankan apa pun. Kolom "diuji di" menyebut tempat jawaban sebenarnya didapat. Rantai penuh macOS tidak diklaim dari uji satu Mac (GF-MAC2).

Ringkasan hasil:

| ID | Topik | Termuat tanpa perubahan bentuk? | Penutup |
|---|---|---|---|
| KT-1 | Kursor macOS yang dilepas dari mouse | Ya, semua hasil | WS-20 |
| KT-2 | Pointer absolut Wayland (libei) | Ya, semua hasil | WS-72 |
| KT-3 | Clipboard Wayland tanpa fokus | **Sebagian**: perilaku termuat; pelaporan statis ke `Hello` butuh **U-1** | WS-72 (+ WS-01/14 bila U-1) |
| KT-4 | Satuan dan arah scroll macOS | Ya | WS-20 |
| KT-5 | Privasi pasteboard macOS 27 | Ya | WS-21 |
| KT-6 | Hook Windows dicopot diam-diam | Ya | WS-70 |
| KT-7 | Pengulangan tuts hasil injeksi | Ya (internal adaptor) | WS-20/70/71/72 |
| KT-8 | Ketersediaan dan perilaku InputCapture | Ya (aturan **U-3(o)**, komentar) | WS-72 |
| KT-9 | Skala dan akselerasi gerak relatif libei | Ya | WS-72 |
| KT-10 | Izin Jaringan Lokal macOS 27 | Ya | WS-03, WS-60 |
| KT-11 | Tulis-bersyarat clipboard X11 via stempel waktu | Ya | WS-71 |
| KT-12 | Peran peripheral BLE per OS | Ya | WS-74 |

---

## KT-1. Kursor yang dilepas dari mouse di macOS

**Pertanyaan.** Saat `Suppress` aktif, kursor lokal harus diam dan delta mentah tetap sampai ke router. Mekanisme yang direncanakan: tap aktif menjatuhkan event, `CGAssociateMouseAndMouseCursorPosition(false)` memutus kursor dari mouse, `CGWarpMouseCursorPosition` memindahkan kursor, `kCGMouseEventDeltaX/Y` memberi delta. Tidak pasti: (a) apakah pemutusan benar-benar membekukan kursor; (b) apakah tap tetap menerima delta bermakna saat terputus; (c) apakah event mouse yang *diposting* (sink) menggerakkan kursor saat terputus; (d) apakah `warp` berlaku saat terputus; (e) apakah kursor dapat disembunyikan dari proses latar belakang (R-8). Rencana asal (plan "Ketidakpastian teknis" butir 1): WS-20 mencobanya lewat bundel uji-diri (butuh H-1b); K-3 tidak boleh bergantung pada jawabannya.

| # | Hasil | Perilaku adaptor mac | Pemetaan K-3 (yang dipakai) | Efek lain |
|---|---|---|---|---|
| H1 | (a) ya, (b) ya | Baseline: tap jatuhkan event, disosiasi, delta dari field tap | `set_mode(Suppress)`=`Ok`; `Captured::Input{Motion}`; `release`/`set_mode(Observe)` asosiasi ulang | Tidak ada |
| H2 | (a) ya, (b) delta nol atau hilang | Delta dari sumber lain di dalam adaptor: `IOHIDManager` mouse mentah (izin Pemantauan Input yang sama), atau tanpa disosiasi: warp ke jangkar tiap event lalu hitung selisih | Sama: `Captured::Input{Motion}` | Akselerasi mungkin berbeda; kosmetik (R-10) |
| H3 | (a) tidak: kursor tetap bergerak walau event dijatuhkan | Bekukan dengan `warp(jangkar)` tiap event (`CGSetLocalEventsSuppressionInterval(0)`), sembunyikan kursor | Sama; `warp` hanya internal; `SourceCaps.pointer_observe=true` tetap | Kursor dapat berkedip: cacat kosmetik R-8, tidak menghalangi L |
| H4 | (e) kursor tak dapat disembunyikan di latar | Kursor terlihat diam di tepi keluar | Sama | Kosmetik R-8; GF-MAC2 |
| H5 | (c) event posting saat terputus mengacaukan kursor | Hanya relevan bila host yang sama memegang `Suppress` *dan* menjadi tujuan (loopback). Tidak ada jalur produk seperti itu; uji-diri `capture` memakai sumber sintetis, bukan sink | `InputSink` tidak diubah; sink memakai `warp`+event ber-delta bila kursor terasosiasi | Bila engine ternyata dapat memberi lease target ke host yang sedang `Suppress`, tolak di engine (WS-13/30), bukan di K-3 |
| H6 | (d) `warp` diabaikan saat terputus | `release(None, at)`: asosiasi ulang dulu, baru `warp(at)` | `warp` → `Ok`/`Err(Other)`; `release` tetap `Ok` | **Syarat engine**: galat `warp` tidak fatal (kursor mendarat di tepi keluar; kosmetik). Dicatat untuk WS-13 |
| H7 | Tap dinonaktifkan sistem atau Secure Input aktif | Pulih ke `Observe` | `Captured::ForceLocal(TapTimeout)` / `ForceLocal(SecureInput)`; `set_mode(Suppress)` → `Err(WouldBlock)` | D-20, R-9 |
| H8 | Izin Aksesibilitas/Pemantauan Input hilang | Tap mati | `Captured::Stopped(PermissionLost)`; `OsPermissions::status()` menunjukkan `PermState::Denied` pada `accessibility`/`listen_events` | R-1 |

**Kesimpulan.** Tiap hasil dipetakan ke `set_mode`, `warp`, `release`, `Captured::Input`, `ForceLocal`, atau `Stopped` yang sudah ada. Tidak ada hasil yang memaksa perubahan bentuk K-3. Satu syarat perilaku engine (H6) dan satu klarifikasi komentar (U-3 e, f) dicatat.
**Penutup.** WS-20 sub-tugas pertama menjalankan probe (event diposting saat kursor dilepas; delta saat disosiasi; warp; sembunyikan kursor) dari bundel dan mencatat hasil sebagai H1..H6 di laporannya. Rantai penuh pointer: GF-MAC2. Bukti diuji di: Mac lokal, `terblokir-manusia (H-1b)` bila izin belum ada.

---

## KT-2. Pointer absolut di Wayland (libei absolut vs relatif)

**Pertanyaan.** `InputSink.caps().pointer_absolute` pada tujuan Wayland. RemoteDesktop + libei: apakah compositor menawarkan perangkat pointer **absolut** dengan region yang menutupi semua monitor, tanpa aliran ScreenCast? Plan: "Apakah compositor Wayland menyediakan pointer absolut lewat libei tanpa stream ScreenCast" (WS-72 melaporkan per backend). Pada sisi pengendali, InputCapture hanya memberi gerak relatif dan posisi awal `cursor_position` (itu sudah dimodelkan oleh `SourceCaps.barriers`).

| # | Hasil | Perilaku adaptor wl | Pemetaan K-3 | Perilaku engine (sudah ada, D-09) |
|---|---|---|---|---|
| A1 | EIS menawarkan perangkat absolut dengan region yang cocok dengan semua `MonitorInfo` | `MoveTo` → koordinat region dari `denormalize` | `SinkCaps{pointer_absolute:true,..}`; `Hello.caps` `POINTER_ABSOLUTE` | Pengendali mengirim `MoveTo` |
| A2 | Absolut hanya lewat D-Bus `NotifyPointerMotionAbsolute` yang butuh sesi ScreenCast + `stream` | **Tidak membuka ScreenCast** di v1 (dialog dan indikator berbagi layar tambahan) | `pointer_absolute:false` | Pengendali mengirim `Motion` |
| A3 | Hanya relatif | `Motion` via `ei_device_pointer_motion` | `pointer_absolute:false` | `Motion` |
| A4 | Absolut hanya menutup sebagian monitor | Semua-atau-tidak: `SinkCaps` satu bool | `pointer_absolute:false` bila ada monitor tak tercakup | `Motion` |
| A5 | Perangkat absolut tersedia tapi `paused`/dilepas compositor di tengah | `dispatch` → `Err(Other)` | Galat `dispatch` mengakhiri lease (F-5) | Lease berakhir, fokus kembali |
| A6 | Kemampuan baru diketahui setelah sesi berdiri | Sesi dibangun saat peran mendengarkan dinyalakan (T-1) | `caps()` dibaca tiap `Hello`; ubah → sambung ulang | Tanpa pesan `CapsChanged` |
| A7 | Tujuan relatif tak dapat memosisikan kursor di tepi masuk | Kursor mulai dari posisi terakhir | `Motion` saja | **T-4**: diterima |
| A8 | Compositor tanpa RemoteDesktop/EIS sama sekali | `adapters()` memberi sink dengan semua cap `false` | `SinkCaps` semua `false` = tanpa tujuan (U-3(o)); tidak ada `CONTROL_TARGET` | UI melabeli |

**Kesimpulan.** Semua hasil termuat oleh `SinkCaps.pointer_absolute` + `Caps::POINTER_ABSOLUTE` + galat `dispatch`, tanpa perubahan bentuk. Satu klarifikasi komentar (U-3(o)).
**Penutup.** WS-72 sub-tugas 2 menjalankan di GNOME dan KDE (GF-WL per compositor), mencatat A1..A4 per compositor; sampai itu, status `adaptor-terkompilasi` dan `pointer_absolute:false` secara bawaan (tidak melaporkan kemampuan yang tak terbukti).

---

## KT-3. Clipboard di Wayland tanpa fokus

**Pertanyaan.** Protokol inti `wl_data_device` hanya memberi seleksi kepada klien berfokus keyboard dan hanya menerima `set_selection` dengan serial input terbaru; aplikasi tray latar belakang tidak dapat memantau atau menulis. Protokol alternatif: `ext_data_control_v1`/`zwlr_data_control_v1` (latar belakang; ketersediaan per compositor tak pasti), atau portal `Clipboard` di dalam sesi RemoteDesktop. Monitor D-12 (`peek` + token, polling 250 ms) mengandaikan akses latar belakang.

| # | Hasil | Perilaku adaptor wl | Pemetaan K-3 | Status |
|---|---|---|---|---|
| C1 | `ext/wlr data-control` tersedia | Utas event tunggal pada koneksi Wayland; token = penghitung adaptor tiap event `selection`; `peek` dari daftar MIME tanpa `receive`; tulis dengan `set_selection` | `change_token`, `peek`, `read`, `write_*` (periksa-lalu-tulis, jendela perlombaan T-12), `ClipMeta.sensitive/ours` via MIME `x-kde-passwordManagerHint`/`application/x-tetituts-origin` | Penuh; `ClipCaps{text,files}` benar |
| C2 | Hanya portal Clipboard (dalam RemoteDesktop) | Token naik pada `SelectionOwnerChanged`; baca `SelectionRead`; tulis `SetSelection` + `SelectionWrite(serial)` | Sama; `PermKind::Pasteboard` = persetujuan portal | Bergantung versi portal dan apakah sesi InputCapture-saja punya klip (pengendali tanpa sesi RemoteDesktop: klip mati di sisi itu) |
| C3 | Hanya `wl_data_device` | Tidak ada akses latar belakang; tidak membuat jendela agar mendapat fokus | `change_token()`=0 konstan; `peek/read/write_*/clear_if_token` → `Err(Unsupported)` (`ClipWriteError::Io(Unsupported)`) | Mati; UI melabeli per compositor (R-11, WS-72 butir 4) |
| C4 | Tersedia tapi perlu dialog tiap sesi | `status().pasteboard`=`NotDetermined` lalu `Granted`/`Denied` | `OsPermissions::status`, `request(Pasteboard)` | Clipboard tak diiklankan sampai `Granted` (T-1) |
| C5 | Sebagian: teks ya, berkas tidak (MIME `text/uri-list` tak dilayani) | Laporkan hanya yang pasti | `ClipCaps{text:true,files:false}` | Penuh sebagian |
| C6 | Baca ya, tulis tidak (atau sebaliknya) | Laporkan konservatif (`false`) | `ClipCaps` | Satu pasang bool; asimetri dilaporkan sebagai mati |
| C7 | Isi gambar-saja atau jenis lain | Bukan teks/berkas | `ClipMeta.kind: None` | Tidak diumumkan; token berubah, jadi penerapan yang berjalan dibatalkan (D-12) |
| C8 | Isi yang kita tulis hilang saat aplikasi keluar | Pemilik seleksi harus hidup | — | **T-13** |

**Kesimpulan.** Perilaku (galat `Unsupported`, token konstan, `PermState`, `ClipMeta.kind: None`) termuat tanpa perubahan bentuk. **Yang tidak termuat:** C3/C5/C6 membutuhkan pelaporan *statis* ke `Hello.caps` (`CLIP_TEXT`, `CLIP_FILES`), dan K-3 tidak punya tempat untuk kemampuan clipboard (hanya `SinkCaps.pointer_absolute`). Itu **usulan U-1** (`ClipboardBackend::caps() -> ClipCaps`). Tanpa U-1, satu-satunya jalan adalah probing `peek()`→`Unsupported`, yang tidak statis dan tidak membedakan teks dan berkas.
**Penutup.** WS-72 sub-tugas 4 mendeteksi C1..C6 di kedua compositor dan mendaftarkan butir GF-WL; keputusan U-1 oleh Opus sebelum WS-01 menulis kerangka.

---

## KT-4. Satuan dan arah scroll di macOS

**Pertanyaan.** Faktor 1/120 takik → piksel Quartz yang terasa wajar; apakah scroll yang diposting lewat `CGEventPost` mengalami pembalikan "natural scrolling" kedua kali; apakah event yang ditangkap sudah terbalik oleh pengaturan alami; peran fase momentum.

| # | Hasil | Perilaku | Pemetaan K-3 |
|---|---|---|---|
| S1 | Event tangkapan sudah terbalik oleh natural scrolling dan posting tidak dibalik lagi | Adaptor capture meneruskan tanda apa adanya | `Captured::Input{Scroll}` positif = atas (K-1) bila tanda dinormalkan oleh adaptor |
| S2 | Posting dibalik lagi oleh sistem | Sink membalik tanda secara internal | `dispatch(Scroll)` tak berubah |
| S3 | Trackpad menghasilkan delta halus dan momentum | Akumulasi di adaptor; momentum diteruskan sebagai delta biasa | `Scroll{dx,dy}` 1/120; sisa dibuang di `finish_cleanup` |
| S4 | Faktor piksel/takik berbeda per aplikasi | Satu faktor terukur (WS-20) | Tak ada |

**Kesimpulan.** Tanda dan satuan sudah ditetapkan K-1/D-10; selisih diserap di adaptor. Tanpa perubahan bentuk. **Penutup.** WS-20 sub-tugas 3 (ukur, "arah benar"), tervalidasi lewat uji-diri `input`.

---

## KT-5. Privasi pasteboard macOS 27

**Pertanyaan.** Apakah membaca isi/jenis/`changeCount` pasteboard umum tanpa interaksi memunculkan izin; API mana yang aman (plan butir ketidakpastian "Perilaku privasi pasteboard macOS 27").

| # | Hasil | Perilaku | Pemetaan K-3 |
|---|---|---|---|
| P1 | `changeCount` dan daftar tipe tanpa dialog; baca isi memicu dialog | `peek` tanpa membaca isi; `read` hanya di `ClipFetch` (D-12) | `PermState::NotDetermined` sampai pembacaan pertama lalu `Granted`/`Denied` pada `pasteboard` |
| P2 | Dialog bahkan untuk daftar tipe | `peek` dijaga status izin; `change_token` tetap jalan | `peek` → `Err(PermissionDenied)` saat `Denied`; engine tidak mengumumkan |
| P3 | Tidak ada dialog sama sekali | — | `PermState::NotApplicable` atau `Granted` |
| P4 | Pengguna menolak "tempel dari aplikasi lain" | `read` ditolak | `Err(PermissionDenied)`; onboarding (H-1b) |
| P5 | Tes dengan pasteboard bernama lulus palsu (R-26) | Uji-diri memakai pasteboard umum | Tak ada |

**Kesimpulan.** Termuat: `ClipboardBackend` galat, `PermKind::Pasteboard`, `PermState`. Tanpa perubahan. **Penutup.** WS-21 sub-tugas 1 (riset lebih dulu), uji-diri `clipboard` dari bundel; H-1b.

---

## KT-6. Hook Windows dicopot diam-diam

**Pertanyaan.** `WH_*_LL` yang melewati `LowLevelHooksTimeout` dicopot tanpa notifikasi.

| # | Hasil | Pemetaan K-3 |
|---|---|---|
| W1 | Hook bertahan | Normal |
| W2 | Dicopot, pengawas mendeteksi lewat sonde ber-TAG | `Captured::ForceLocal(TapTimeout)`, turun ke `Observe`, pasang ulang hook |
| W3 | Dicopot, tak terdeteksi | Input lokal otomatis mengalir (gagal-terbuka); tujuan tidak lagi menerima event, lease kedaluwarsa oleh tenggat (D-05); `set_watchdog` opsional menutup |
| W4 | Desktop aman/UAC: hook tak menerima apa pun | Lease kedaluwarsa; T-5/T-7 |

**Kesimpulan.** Termuat (`ForceReason::TapTimeout`, `set_watchdog`, tenggat lease). Tanpa perubahan. **Penutup.** WS-70 sub-tugas 2; GF-WIN.

---

## KT-7. Pengulangan tuts hasil injeksi

**Pertanyaan.** Apakah OS tujuan mengulang tuts yang ditahan lewat injeksi (D-10 asumsi: macOS/Windows tidak; X11/Wayland: tidak pasti).

| # | Hasil per backend | Aturan |
|---|---|---|
| R1 | OS tidak mengulang | Adaptor mengulang (`repeat.rs`) |
| R2 | OS mengulang (server X; klien Wayland) | Adaptor tidak mengulang; bila dua-duanya aktif: tuts ganda terlihat jelas dan diuji |

**Kesimpulan.** Keputusan konstan internal per adaptor; `InputSink` tak berubah (`dispatch(Down)` sekali, `Up` sekali). **Penutup.** WS-20 dan GF-WIN mengonfirmasi R1; WS-71 (Xvfb bila Q-1) dan WS-72 (GF-WL) mengonfirmasi R2.

---

## KT-8. Ketersediaan dan perilaku portal InputCapture

**Pertanyaan.** Versi dan dukungan compositor untuk `InputCapture`, ketersediaan `cursor_position` pada `Activated`, jalan keluar darurat compositor, dan cara kerja `Disabled/Deactivated`.

| # | Hasil | Pemetaan K-3 |
|---|---|---|
| I1 | Portal/antarmuka tidak ada | `SourceCaps{false,false}` = tanpa sumber; `start` → `Err(Unsupported)`; tanpa `CONTROL_SOURCE` (U-3(o)) |
| I2 | Ada, pengguna menolak dialog | `start` → `Err(PermissionDenied)`; saat berjalan: `Stopped(PermissionLost)` |
| I3 | `Activated` tanpa posisi kursor | Adaptor mengisi `x,y` dari barrier (titik tengah segmen bila perlu); `Activated{x,y}` tetap `i32` |
| I4 | `Deactivated`/`Disabled` oleh compositor | `ForceLocal(CompositorReleased)`; adaptor `Enable` ulang |
| I5 | Aktivasi lama setelah `ZonesChanged` | `release` untuk aktivasi lama diabaikan (kontrak sudah ada); `rev` lama dibuang router |
| I6 | Compositor tanpa jalan keluar darurat dan klien beku | **T-18**; mitigasi: chord + watchdog di utas terpisah; butir GF-WL |

**Kesimpulan.** Termuat; komentar U-3(o). **Penutup.** WS-72; GF-WL.

---

## KT-9. Skala dan akselerasi gerak relatif libei

**Pertanyaan.** Unit delta dari EIS (piksel logis atau unit perangkat) dan apakah compositor menerapkan akselerasi pada `ei_device_pointer_motion`.

| # | Hasil | Pemetaan |
|---|---|---|
| M1 | Piksel logis, tanpa akselerasi tambahan | `Motion` apa adanya |
| M2 | Unit lain atau diakselerasi | Faktor tetap terukur dikalikan di adaptor (kedua arah); `Motion` tetap piksel logis K-1 |

**Kesimpulan.** Dikonversi di adaptor; tanpa perubahan. **Penutup.** WS-72 (GF-WL); selisih rasa diterima (T-3).

---

## KT-10. Izin Jaringan Lokal macOS 27

**Pertanyaan.** Perilaku izin untuk soket multicast mentah; tidak ada API preflight.

| # | Hasil | Pemetaan K-3 |
|---|---|---|
| N1 | Diberikan saat pemakaian pertama | `PermStatus.local_network`: `NotDetermined` → `Granted` |
| N2 | Ditolak | `Denied` (disimpulkan dari galat); IP manual tetap jalan (R-15) |
| N3 | Tak dapat ditentukan | `PermState::Unknown` |

**Kesimpulan.** `PermState` sudah memuat `Unknown`/`NotDetermined`. **Penutup.** WS-03, WS-60 mencatat hasil nyata (L-12).

---

## KT-11. Tulis clipboard X11 bersyarat lewat stempel waktu

**Pertanyaan.** Apakah `SetSelectionOwner(time = stempel terakhir)` benar-benar bertindak sebagai tulis-bersyarat atomik, dan apakah `XFixes` memberi `selection_timestamp` yang andal.

| # | Hasil | Pemetaan K-3 |
|---|---|---|
| X1 | Bekerja | `write_*(expect)`: stempel lebih baru → seleksi tak berubah → `Err(Changed)`; atomik |
| X2 | Stempel tak andal / server mengabaikan | Periksa-lalu-tulis seperti macOS (T-12) |

**Kesimpulan.** Kedua hasil termuat oleh `ClipWriteError::Changed`; "backend yang punya operasi atomik memakainya" (D-12) tanpa bentuk baru. **Penutup.** WS-71 (Xvfb bila Q-1; GF-X11).

---

## KT-12. Peran peripheral BLE per OS

**Pertanyaan.** Apakah peran peripheral (GATT server + iklan) tersedia di macOS/Windows/BlueZ pada adaptor yang ada.

| # | Hasil | Pemetaan K-3 |
|---|---|---|
| B1 | Tersedia | `BleTransport::advertise` → `Ok` |
| B2 | Tidak tersedia | `advertise(true, ..)` → `Err(Unsupported)`; peran central tetap bekerja (D-18 tak bergantung peran) |
| B3 | Radio mati / izin ditolak | `Err(NotConnected)` / `PermStatus.bluetooth=Denied` |

**Kesimpulan.** Termuat. **Penutup.** WS-74; GF-BLE.

---

## Hasil yang tidak termuat tanpa perubahan bentuk

Hanya satu, dan kecil: **KT-3** (kemampuan clipboard per backend untuk `Hello`) → **U-1**. Dua usulan lain dari `kecocokan-port.md` bukan berasal dari ketidakpastian ini tetapi dari analisis metode: U-2 (`ForceReason::Overflow`, opsional) dan U-3 (komentar saja).
