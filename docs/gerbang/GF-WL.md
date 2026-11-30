# GF-WL: Linux Wayland, GNOME dan KDE terpisah, kedua peran, clipboard sesuai kemampuan compositor

Status gerbang: belum dijalankan (tidak ada perangkat). Jangan ubah status sel matriks dari bukti lokal.

## Tujuan

Membuktikan adaptor Wayland (`platform/linux/src/wayland/`, fitur Cargo `wayland`, eksperimental, status keluaran awal `adaptor-terkompilasi`) pada PC Linux nyata: pengendali lewat portal InputCapture (penghalang tepi, aktivasi oleh compositor), tujuan lewat portal RemoteDesktop + libei, dan clipboard sesuai kemampuan compositor dengan pelaporan kemampuan yang jujur. GNOME dan KDE Plasma diuji TERPISAH (dua run, dua lembar hasil); lulus pada satu tidak menular ke yang lain. Kriteria bersumber dari plan asal bagian 4 (baris Linux Wayland), 5, 6 dan 8. Rute: `lan`. Drag native Wayland di luar lingkup plan (TIDAK termasuk butir 8; tidak ada jalur yang didukung bagi aplikasi pihak ketiga); jalurnya zona drop.

## Perangkat dan prasyarat

| Butir | Syarat |
|---|---|
| Perangkat | 1 PC Linux yang dapat menjalankan sesi GNOME Wayland dan sesi KDE Plasma Wayland (dua sesi terpisah pada mesin yang sama, atau dua mesin) (L) + 1 perangkat pendamping P di LAN yang sama (OS apa pun dengan build yang sudah dikenal baik, termasuk PC Linux kedua; pilih P sehingga tabel "Pasangan berarah" di [README.md](README.md) terisi) + 1 perangkat ketiga C (OS apa pun) WAJIB untuk Broadcast ke subset (GF-WL.3). L menjadi tujuan lalu pengendali di tiap compositor. Banyak tujuan dan alur lewat hub: GF-LAN.9 (`X-MULTI-3`). |
| OS | Distro, versi, kernel; compositor dan versinya (GNOME Shell/Mutter, KWin/Plasma); versi `xdg-desktop-portal` dan backend (`-gnome`, `-kde`); `libei`/EIS; pengelola berkas dicatat. Periksa `echo $XDG_SESSION_TYPE` = `wayland`, `echo $XDG_CURRENT_DESKTOP`, dan `busctl --user introspect org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop | grep -E "InputCapture|RemoteDesktop|Clipboard"` (portal apa yang ada dan versinya dicatat). |
| Paket bangun | Paket pengembangan Tauri 2 untuk Linux (webkit2gtk 4.1, gtk3, appindicator, rsvg) dan toolchain Rust. |
| Sesi | Sesi desktop yang sudah masuk dan terbuka; dialog izin portal muncul sebagai UI compositor dan dijawab oleh penguji. |
| Sesi kedua | Siapkan SSH/tty lain untuk `kill` bila input terkunci; catat cara penghentian capture dari compositor bila pintasan aplikasi tidak bekerja. |
| Firewall | Izinkan port aplikasi (`--port`) pada LAN; catat perubahan. |
| Git | Hash commit build dicatat. |

## Langkah 0: bangun dan luncurkan

Di L, root repo, untuk tiap compositor (GNOME dulu atau KDE dulu; ulangi seluruh langkah per compositor):

1. Bangun aplikasi desktop DENGAN fitur `wayland` (backend Wayland berada di balik fitur ini; tanpa fitur, sesi Wayland memakai komponen nol), tanpa `dev-hooks`:
   ```sh
   cargo build --locked --release --manifest-path desktop/Cargo.toml --features wayland
   ```
2. Luncurkan dengan profil terpisah per compositor (`gf-gnome`, `gf-kde`):
   ```sh
   desktop/target/release/tetituts-desktop --profile gf-gnome --port 47100
   ```
3. Aktifkan backend Wayland saat runtime: sesuai plan WS-40, backend tetap mati sampai pengaturan eksperimental `experimental.wayland` dinyalakan (letak di UI Pengaturan: menunggu WS-40/WS-53; jangan mengarang nama lain). Nyalakan di L lalu mulai ulang aplikasi bila diminta.
4. Pastikan adaptor NATIVE Wayland terpilih, bukan komponen nol dan bukan XWayland/X11:
   - a. Catat `XDG_SESSION_TYPE`, `WAYLAND_DISPLAY`, `DISPLAY`. Pemilih backend (`platform/linux/src/lib.rs`): `XDG_SESSION_TYPE=wayland` memilih Wayland; sesi Wayland TANPA fitur `wayland` menghasilkan komponen nol dan TIDAK jatuh ke XWayland (itu perilaku yang diuji, GF-WL.9).
   - b. Tidak ada berkas `dev-hooks-active.json` di direktori profil dan tidak ada variabel `TETITUTS_*`.
   - c. Setelah pairing (GF-WL.1), kemampuan yang dilaporkan L (`Hello.caps`, label dukungan di UI peer P) sesuai desain Wayland: `CONTROL_SOURCE` (pengendali, `SourceCaps { pointer_observe: false, barriers: true }`), `CONTROL_TARGET`; `POINTER_ABSOLUTE`, `CLIP_TEXT`, `CLIP_FILES` HANYA bila tersedia. Kemampuan kosong semua = komponen nol terpilih = Langkah 0 gagal. Penampil kemampuan di UI: menunggu WS-40 dan WS-53 (label dukungan); sampai ada, bukti = log diagnostik adaptor dari WS-40 (nama berkas/jalur: menunggu WS-40).
   - d. Uji-diri: tidak ada `--self-test` untuk Linux (K-9 hanya macOS); tidak ada uji-diri yang diklaim di sini. WS-72 tidak menambahkan uji-diri Linux. Bila WS-40 menambahkannya, catat nama mode (menunggu WS-40).
   - e. Dialog izin portal (InputCapture, RemoteDesktop, Clipboard) benar-benar muncul pada pemakaian pertama dan dijawab; catat teks dan pilihannya. Catatan desain: clipboard Wayland hanya lewat jalur data-control (C1, `ext_data_control_v1`/`zwlr_data_control_v1`); jalur portal Clipboard (C2) `belum dikerjakan`, jadi dialog izin Clipboard tidak diharapkan muncul dari adaptor ini.
   - f. Catat versi antarmuka portal tanpa memicu dialog (mis. `busctl --user introspect ...` pada Langkah OS di atas): InputCapture, RemoteDesktop (ConnectToEIS butuh versi >= 2; di bawah itu dispatch `Unsupported` dan `caps` mati) dan Clipboard, per compositor dan per rilis backend (`-gnome`, `-kde`). Probe InputCapture pada startup dingin (xdg-desktop-portal belum hidup): `SourceCaps.barriers` bisa baru benar pada panggilan sesudah portal menjawab; engine membaca `source.caps()` sekali saat `Control::spawn`, jadi catat apakah L perlu memulai ulang agar `CONTROL_SOURCE` muncul (pengamatan, bukan perubahan engine).

## Langkah uji

Ulangi seluruh blok untuk GNOME, lalu untuk KDE. L -> P = L pengendali (InputCapture). P -> L = P pengendali, L tujuan (RemoteDesktop + libei).

- **GF-WL.1 Pairing dan izin.** Pairing kode 6 digit dengan P; konfirmasi di kedua sisi; izin kendali, Broadcast, clipboard, file per arah. Hasil: saling online.
- **GF-WL.2 Pengendali: aktivasi tepi (L -> P).** Pilih tujuan P (kelompok/tujuan menyiapkan capture); tata letak dengan P di sisi layar L. Hasil: penghalang tepi dipasang pada zona compositor; saat kursor menyentuh tepi, compositor mengaktifkan capture dan pengiriman dimulai (`Activated`); tidak ada pengiriman sebelum aktivasi; ketik 200 karakter acak ke aplikasi P (tepat sekali per tuts), klik, scroll; kembali ke L lewat tepi (`release` dengan posisi) dan input lokal pulih. Catat per compositor (butir WS-72): (1) apakah `Activated` selalu membawa `barrier_id`, `activation_id` dan `cursor_position`; (2) urutan sinyal `Activated` (D-Bus) terhadap event libei pertama (soket): event yang tiba sebelum `Activated` dibuang, ukur jumlah yang hilang; (3) setelah `release` dengan posisi, kursor kembali di posisi itu (selisih <= 1 px) dan `Deactivated` susulan TIDAK menimbulkan `ForceLocal`; (4) `release` untuk `activation_id` lama tidak melepas aktivasi baru (aktifkan lagi cepat berturut-turut); (5) handshake libei dan `SeatAdded`/`DeviceAdded`: apakah perangkat baru muncul tiap aktivasi (capture mengikat kemampuan sekali pada `SeatAdded`); (6) satuan delta relatif libei (piksel logis tanpa akselerasi? bila tidak, `MOTION_SCALE` perlu diubah) dan perilaku scroll (diskrit dan delta bersamaan; kalibrasi `PX_PER_NOTCH`; arah scroll libei: tanda mengikuti konvensi libinput, verifikasi arah di tiap compositor); (7) sinyal portal tidak disaring per sesi (path sesi tak terjangkau API publik): konfirmasi tidak ada sinyal sesi lain yang terbawa. CPU capture: utas `tetituts-wl-ei` mendekati 0% saat sesi hidup dan diam (`top`/`pidstat`), dan event tetap tanpa jeda tambahan.
- **GF-WL.3 Fokus manual dan Broadcast ke subset sebagai pengendali (butuh C).** L pengendali dengan dua tujuan P dan C. (a) Pilih P lewat pemilih perangkat (bukan lintas tepi) dan ketik 100 karakter acak. (b) Broadcast ke {P} saja, ketik 100 karakter: P menerima 100 tepat sekali, C menerima 0. (c) Broadcast ke {P, C}: keduanya 100 identik. Catat persis apa yang terjadi di tiap compositor, termasuk pesan di UI. Desain (R-11, T-8 di `docs/kontrak/kecocokan-port.md` bagian 5): portal tidak menyediakan aktivasi dari klien, jadi fokus manual dan Broadcast mungkin hanya dapat berjalan setelah aktivasi compositor atau dilaporkan tidak tersedia. Bila begitu, langkah itu `gagal` dengan catatan "batas: T-8" (bukan P1 bila UI melabelinya dan tidak ada input terkunci); sel Broadcast tidak naik. Tanpa C: (b)-(c) `belum dikerjakan`. Catat juga: `Suppress` tanpa aktivasi dijawab `Unsupported` dan engine menyembunyikan jalur itu karena `SourceCaps.barriers` = true.
- **GF-WL.4 Pelepasan dan penolakan izin.** (a) Tolak izin InputCapture saat diminta: `Stopped(PermissionLost)`, UI menyebut sebabnya, tidak ada input terkunci. (b) Cabut izin/akhiri sesi dari pengaturan compositor saat capture berjalan: `ForceLocal(CompositorReleased)` atau `Stopped`, input lokal pulih. (c) Pintasan penghentian capture: pintasan aplikasi (chord darurat bawaan Ctrl+Alt+Shift+Escape) diuji; bila tidak bekerja pada compositor itu, catat cara penghentian milik compositor yang terbukti dan **Ambil alih** di tujuan. (d) Ctrl dan tombol mouse ditahan saat putus: bunuh proses L; putus jaringan L: tujuan P melepas semuanya; ukur waktu. (e) Aktivasi lama: pelepasan untuk aktivasi yang sudah usang diabaikan (aktifkan lagi cepat berturut-turut, catat tidak ada pelepasan salah-sasaran). (f) `ForceLocal(CompositorReleased)`: tekan pintasan bawaan compositor (mis. Escape), kunci layar, dan `Deactivated`/`Disabled` saat capture aktif; `Enable` ulang berhasil sesudahnya. (g) Jalan keluar darurat (T-18): saat klien dibekukan (`kill -STOP`) pada capture aktif, catat apakah compositor menyediakan pelepasan (Escape/timeout); chord dan watchdog hidup di proses yang sama, dan `Release` lewat utas portal dapat tertunda bila utas itu menunggu panggilan portal lain. (h) Portal macet tidak membekukan engine: `set_barriers`/`release` kembali `TimedOut` dalam <= 3 detik, dan keluar dari aplikasi tidak tertahan utas portal. (i) `any_held` hanya terlacak (T-9): tahan tuts SEBELUM aktivasi, lalu lintasi tepi; catat tuts tersangkut di P.
- **GF-WL.5 Perubahan monitor.** Ubah susunan/resolusi/skala monitor L (atau cabut/sambung) saat terhubung, lalu lintasi tepi menuju P 10 kali: penghalang dipasang ulang dengan `rev` baru dan jalur hanya aktif di zona yang valid; tidak ada pengiriman memakai penghalang lama; catat perilaku tiap compositor. Catat juga: (a) `ZonesChanged` memasang ulang atau membatalkan penghalang; adaptor TIDAK memicu `MonitorProvider::watch` saat `ZonesChanged` (hanya perubahan `wl_output`/xdg-output, yang diharapkan berubah bersamaan): konfirmasi engine menerima `rev` baru; (b) id monitor stabil (apakah `name` wl_output v4/xdg_output terisi dan stabil, mis. "DP-1"/"eDP-1"; fallback make-model@posisi tidak stabil, T-11); (c) skala pecahan (1,5 melapor 1500 atau tidak; `wl_output.scale` hanya bilangan bulat); (d) ruang koordinat xdg_output logis sama persis dengan zona `GetZones` (x, y, lebar, tinggi) pada multi-monitor dan skala bukan 1; (e) hot-plug: tiap `done` menghasilkan satu snapshot berbeda, dan monitor yang dicerminkan (tumpang tindih, D-11); (f) rotasi (transform 90/270).
- **GF-WL.6 Tujuan: RemoteDesktop + libei (P -> L).** Kendalikan L dari P: ketik 200 karakter acak ke editor, klik, klik ganda, scroll, seret-seleksi, modifier. Hasil: tepat satu kali per tuts; gerak relatif sebagai dasar bekerja; `MoveTo` absolut hanya bila `POINTER_ABSOLUTE` dilaporkan (bila ya, selisih <= 1 px di empat sudut dan tengah; bila tidak, UI melabeli dan perilaku relatif dicatat); izin RemoteDesktop (dialog, token tersimpan atau tidak, perilaku saat restart aplikasi) dicatat; penolakan izin: `Stopped(PermissionLost)`. Catat per compositor (butir WS-72): (1) dialog RemoteDesktop: muncul pada `Start`, isinya (kontrol keyboard/pointer, tanpa layar), muncul tiap sesi (tanpa restore token) dan perilaku bila ditolak (`PermissionDenied`, `caps` mati; satu percobaan sesi per `arm()`, jadi sesudah penolakan `caps` mati sampai `Sink` baru); (2) pointer absolut KT-2: apakah EIS menawarkan `ei_pointer_absolute` TANPA sesi ScreenCast (adaptor tidak membuka ScreenCast), apakah `regions` menutupi semua monitor dengan koordinat logis sama dengan `MonitorInfo` dan satu region per output (A1..A4); relatif saja membuat tujuan tak dapat memosisikan kursor di tepi masuk (T-4, ukur posisi awal kursor saat lease mulai); (3) satuan dan akselerasi gerak relatif (rasio delta masuk terhadap perpindahan kursor); (4) kode tuts evdev, tombol (`BTN_LEFT/RIGHT/MIDDLE`), arah scroll (`scroll_discrete` 120 per takik), apakah keyboard/pointer/scroll/button perangkat terpisah atau gabungan, dan layout keymap tujuan; (5) stempel waktu `frame` = 0 diterima mutter/KWin (bila tidak, tuts/gerak tidak sampai: adaptor perlu jam monotonik); (6) cleanup saat putus: tutup sesi, cabut izin, matikan portal saat tuts tertahan: compositor melepas tuts; (7) jeda perangkat: kapan compositor mengirim `Paused` (kunci layar, pindah VT) dan perilaku `Resumed` (adaptor memanggil `start_emulating` ulang); (8) waktu dari `arm()` sampai `caps` benar (dialog + handshake, T-1) dan perilaku bila pengguna lama menjawab dialog; (9) auto-repeat tuts di klien (T-6): tahan tuts 2 detik dan catat apakah tujuan mengulang sendiri (adaptor tidak membuat ulang); (10) tulisan yang tertahan (`WouldBlock`) di-flush paling lambat 50 ms kemudian: amati tidak ada input tersendat; (11) kalibrasi `PX_PER_NOTCH`.
- **GF-WL.7 Clipboard sesuai kemampuan (X-WL-CLIPCAPS).** Catat kemampuan yang DILAPORKAN L (`CLIP_TEXT`, `CLIP_FILES`) dan jalur yang dipakai (protokol kendali-data bila compositor menyediakan, atau portal clipboard dalam sesi RemoteDesktop; tidak ada polling yang mengandaikan akses latar belakang). Lalu uji kenyataannya: teks Unicode dua arah L <-> P (beraksen, CJK, emoji, 1 MiB), tidak memantul; file (multi-file, folder bertingkat, nama Unicode) bila `CLIP_FILES` dilaporkan, tempel di pengelola berkas L dengan hash identik. Hasil yang dicari: kemampuan yang dilaporkan = kemampuan yang terbukti (tidak melapor lebih); bila compositor tidak menyediakan, kemampuan dilaporkan mati dan UI melabelinya, opsi kirim eksplisit tersedia. Tabel kemampuan per compositor diisi di lembar hasil. Harapan desain yang DIUJI (bukan diklaim): GNOME/Mutter tanpa data-control: tidak ada akses clipboard latar belakang (kasus C3), kemampuan clipboard dilaporkan mati dan UI melabelinya; tidak ada jalur portal Clipboard (C2 `belum dikerjakan`). KDE/KWin dengan data-control (`ext` dan/atau `wlr`; ext lebih dulu): token naik per salinan, `peek` memberi jenis yang benar, baca teks dan berkas, tulis lalu tempel di aplikasi lain, dan gema `selection` atas tulisan sendiri benar-benar datang dan tidak menaikkan token dua kali. Cek memang ada/tidaknya `ext`/`wlr` data-control di tiap compositor. Catat juga: (a) tempel berkas dari `text/uri-list` + `x-special/gnome-copied-files` di Nautilus/Dolphin/Thunar (catat per pengelola; bila gagal, `CLIP_FILES` harus diturunkan); (b) T-13: isi yang kita tulis hilang saat proses keluar, dan Klipper (KDE) dapat mengambil alih; (c) `sensitive` (`x-kde-passwordManagerHint` dari KeePassXC/Bitwarden/Klipper) dan `ours` (profil lain pada sesi sama dianggap `ours`; seleksi asing tepat setelah tulis tanpa gema dapat tertelan); (d) T-12: jendela perlombaan periksa-lalu-tulis; (e) compositor yang macet: konstruktor menunggu roundtrip tanpa tenggat (amati aplikasi tidak membeku saat start).
- **GF-WL.8 Sleep dan lock (X-SLEEPLOCK-linux_wayland).** (a) L tujuan: kunci layar saat kendali aktif dan Ctrl ditahan, lalu buka kunci: tuts dilepas, tidak ada input diterapkan ke layar kunci, pulih sesuai desain (sesi portal bertahan atau perlu izin ulang: catat). (b) L tujuan tidur lalu bangun: sama. (c) L pengendali: kunci/tidur saat kendali aktif: kembali lokal; P tanpa tuts tersangkut; capture pulih atau perlu aktivasi ulang (catat). (d) Logout dan masuk kembali: dicatat. (e) Perangkat EIS dijeda saat kunci layar (`Paused`) dan dilanjutkan (`Resumed`): tuts tidak tersangkut dan injeksi berlanjut tanpa izin ulang (catat bila izin ulang diperlukan).
- **GF-WL.9 Tidak jatuh ke XWayland.** (a) Jalankan build TANPA fitur `wayland` di sesi Wayland: aplikasi menyala dengan kemampuan kendali kosong dan UI melabelinya; tidak ada injeksi/capture lewat XWayland. (b) Dengan fitur `wayland` tetapi `experimental.wayland` mati: sama. Hasil: tidak ada input yang diklaim berfungsi padahal hanya mencapai jendela XWayland.
- **GF-WL.10 File transfer dan zona drop.** Zona drop (jatuhkan berkas dari pengelola berkas ke panel aplikasi): L <-> P, multi-file, folder bertingkat, file kosong, nama Unicode, konflik nama, batal; file 1 GiB lewat IP, SHA-256 identik. Catat apakah drop dari pengelola berkas ke jendela aplikasi bekerja di compositor itu (batas Wayland dicatat). Drag native tidak diuji (di luar lingkup plan).
- **GF-WL.11 Kedua peran pada tiap compositor.** Ringkas hasil GF-WL.2..GF-WL.10 per peran untuk compositor itu sebagai dasar butir `X-WL-GNOME` atau `X-WL-KDE`.

## Nilai yang dicatat

| Nilai | Satuan/format | Langkah |
|---|---|---|
| Hash commit; distro, kernel; compositor+versi; versi portal dan backend; libei; pengelola berkas; OS/model P | teks | 0 |
| `XDG_SESSION_TYPE`, `WAYLAND_DISPLAY`, `DISPLAY`, `XDG_CURRENT_DESKTOP` | teks | 0 |
| Caps yang dilaporkan L (`Hello.caps`) per compositor | daftar | 0, 7 |
| Dialog izin portal (teks, pilihan, token tersimpan) | teks | 0, 6 |
| Tuts hilang/ganda dari 200 karakter, kedua arah | bilangan | 2, 6 |
| Perilaku aktivasi tepi dan fokus manual/Broadcast | teks | 2, 3 |
| Selisih posisi absolut (bila `POINTER_ABSOLUTE`) | piksel | 6 |
| Waktu pelepasan dan kembali lokal: chord/penghentian compositor, Ambil alih, bunuh proses, jaringan putus, tidur, kunci; angka mentah dan + 200 ms | ms, menurut AP ([README.md](README.md), "Aturan ukur pelepasan"; penampil `wev` atau halaman uji) | 4, 8 |
| Karakter diterima per tujuan saat fokus manual dan Broadcast (a)/(b)/(c) | bilangan | 3 |
| Lintasan tepi berhasil setelah perubahan monitor; pengiriman lewat penghalang lama | bilangan/10; bilangan | 5 |
| Input lama diterapkan setelah lease berakhir | bilangan (target 0) | 4, 8 |
| Tabel kemampuan clipboard: dilaporkan vs terbukti (teks, file), jalur | tabel | 7 |
| Hash SHA-256 dan waktu (1 GiB) | hex, detik | 10 |

## Kriteria lulus

Dinilai terpisah untuk GNOME dan untuk KDE, kedua peran:
- Langkah 0 terpenuhi (build dengan `wayland`, tanpa kait, backend Wayland native terpilih, kemampuan terisi, bukan XWayland).
- GF-WL.2/6: 0 tuts hilang/ganda; 0 kebocoran input ke aplikasi lokal pengendali setelah aktivasi; tidak ada pengiriman sebelum aktivasi compositor; bila `POINTER_ABSOLUTE` dilaporkan, selisih <= 1 px.
- GF-WL.4/8: pada tiap percobaan, semua tuts/tombol milik sesi dilepas dan pengendali kembali lokal dengan waktu terukur + 200 ms ≤ 2 detik menurut AP (acuan = aksi pemicu; [README.md](README.md), "Aturan ukur pelepasan"); 0 input lama setelah lease dinonaktifkan; input lokal pulih setelah penolakan/pencabutan izin dan pelepasan compositor; cara penghentian yang terbukti tercatat.
- GF-WL.3: (a) P 100/100 karakter lewat fokus manual; (b) P 100/100, C 0; (c) P dan C 100/100 identik; 0 tuts tersangkut. Batas compositor (T-8) membuat langkah ini `gagal` dengan catatan "batas": tidak menaikkan sel, tetapi juga bukan P1 bila UI melabelinya dan tidak ada input terkunci.
- GF-WL.5: setelah tiap perubahan monitor, 10/10 lintasan tepi di zona valid mengaktifkan capture; 0 pengiriman lewat penghalang lama; 0 crash; 0 input terkunci. Compositor yang tidak memasang ulang penghalang: `gagal` dengan catatan "batas"; sel tidak naik.
- GF-WL.6: 0 tuts hilang/ganda dari 200 karakter; klik, scroll, modifier benar; bila `POINTER_ABSOLUTE` dilaporkan, selisih <= 1 px di empat sudut dan tengah. Bukti sel `linux_wayland/target/inject/lan` menyebut "absolut: ya/tidak" per compositor.
- GF-WL.7 (X-WL-CLIPCAPS): kemampuan clipboard yang dilaporkan tidak melebihi yang terbukti pada compositor itu (0 kemampuan dilaporkan tanpa bukti). Sel `linux_wayland/both/clipboard_text/lan` naik hanya bila teks Unicode 1 MiB identik dan tidak memantul pada KEDUA compositor; sel `…/clipboard_files/lan` hanya bila `CLIP_FILES` dilaporkan dan tempel berkas dengan hash identik pada KEDUA compositor. Compositor yang tidak menyediakan clipboard: kemampuan dilaporkan mati (itu lulus untuk `X-WL-CLIPCAPS`), tetapi sel clipboard tidak naik (batas di Bukti).
- GF-WL.9: tidak ada jatuh ke XWayland.
- GF-WL.10: file 1 GiB dan kasus multi-file/folder/Unicode: hash sumber = tujuan, 0 berkas parsial, berkas hanya di folder penerimaan; drop dari pengelola berkas ke panel aplikasi berhasil pada kedua compositor. Compositor yang tidak meneruskan drop ke jendela aplikasi: `gagal` dengan catatan "batas"; sel `drop_zone` tidak naik.
- Tes yang melewati dirinya (cek silang `--features wayland`, tes murni) bukan bukti gerbang. Langkah yang tidak dapat dijalankan dicatat `belum dikerjakan` dan butir/sel terkait tidak ditutup. Hasil satu compositor tidak menutup butir compositor lain.

## Sel matriks yang ditutup

Rujuk `docs/matriks-kemampuan.md`. Os sel = `linux_wayland` (eksperimental). Sel tertutup hanya bila semua langkah yang tercantum untuk sel itu `lulus` di GF-WL untuk GNOME DAN KDE (kapabilitas per compositor tidak digabung diam-diam; bila hanya satu compositor lulus, sel tetap `menunggu-gerbang` dan Bukti mencatat compositor mana yang lulus), DAN GF-LAN lulus dengan sekurangnya satu PC Linux sesi Wayland sebagai Perangkat 1 atau 2 di GF-LAN.1-.5 (peserta, matriks Aturan 3b; sesi X11 pada PC yang sama tidak dihitung; GF-LAN.9 saja tidak dihitung). Fitur tidak perlu diulang di GF-LAN: GF-WL sendiri berjalan di rute `lan`. Batas tercatat (compositor) tidak menaikkan sel.

| Sel grid | Ditutup oleh langkah |
|---|---|
| `linux_wayland/controller/capture/lan` | GF-WL.2, .3, .4, .5 |
| `linux_wayland/target/inject/lan` | GF-WL.6 |
| `linux_wayland/both/clipboard_text/lan` | GF-WL.7 |
| `linux_wayland/both/clipboard_files/lan` | GF-WL.7 |
| `linux_wayland/both/file_transfer/lan` | GF-WL.10 |
| `linux_wayland/both/drop_zone/lan` | GF-WL.10 |
| `linux_wayland/controller/broadcast/lan` | GF-WL.3 (b)-(c) (wajib perangkat ketiga; batas T-8 membuat langkah `gagal` dan sel tidak naik) |
| `linux_wayland/both/drag_native/lan` | TIDAK dapat ditutup: plan TIDAK termasuk butir 8 (drag native Wayland); jalurnya zona drop (Status gerbang JSON saat ini `belum dikerjakan`) |

Butir Tabel B: `X-WL-GNOME` (GF-WL.11 pada run GNOME), `X-WL-KDE` (GF-WL.11 pada run KDE), `X-WL-CLIPCAPS` (GF-WL.7 pada kedua compositor), `X-SLEEPLOCK-linux_wayland` (GF-WL.8). Sel `linux_wayland/*/*/tailscale` dan `linux_wayland/*/*/ble` ditutup GF-TS dan GF-BLE yang mengulang subset fitur dengan Wayland sebagai peserta.

## Bila gagal

Catat compositor, langkah, versi portal/backend, hash build, log aplikasi dan log portal (`journalctl --user -u xdg-desktop-portal*`, tanpa isi clipboard/ketikan/nama berkas pribadi), rekaman layar, dan apakah input tersangkut. Butir gerbang menjadi `gagal` untuk compositor itu; Status gerbang sel terkait tetap `menunggu-gerbang` dengan kolom Bukti berisi "GF gagal <tanggal>, lembar hasil", tanpa klaim parsial. Kegagalan P1 (input terkunci/tersangkut/bocor, berkas rusak) menjadi tiket prioritas tertinggi; ulangi blok terkait setelah perbaikan. Batas yang berasal dari compositor (tidak ada clipboard latar belakang, tidak ada pointer absolut) dicatat sebagai batas di Bukti, bukan disembunyikan; batas tidak menaikkan sel.

## Lembar hasil

```
GF-WL hasil (satu lembar per compositor)
Tanggal:                 Penguji:
Compositor: GNOME | KDE    Versi:
Commit (git rev-parse HEAD):
PC Linux L: distro / kernel / portal+backend (versi) / libei / pengelola berkas / monitor:
XDG_SESSION_TYPE=   WAYLAND_DISPLAY=   DISPLAY=   XDG_CURRENT_DESKTOP=
Perangkat P: OS+versi / build:
Perangkat ketiga C (wajib untuk .3 (b)-(c)): OS / build
Rute: lan   Jaringan:
Langkah 0:  build dengan --features wayland [ ]  experimental.wayland aktif [ ]  tanpa dev-hooks [ ]  caps L terisi [ ]  dialog portal dijawab [ ]
Hasil per langkah (lulus | gagal | terblokir-manusia (H-n) | belum dikerjakan), L->P / P->L:
 .1  .2  .3  .4(a-i)  .5  .6  .7  .8(a-e)  .9  .10  .11
Tabel kemampuan clipboard (dilaporkan vs terbukti):
Nilai (lihat tabel "Nilai yang dicatat"):
Bukti/log (jalur berkas, rekaman):
Butir Tabel B: X-WL-GNOME = ___  X-WL-KDE = ___  X-WL-CLIPCAPS = ___  X-SLEEPLOCK-linux_wayland = ___
Sel grid: tiap sel pada tabel di atas = lulus-gerbang | menunggu-gerbang (lulus-gerbang hanya bila kedua compositor lulus dan GF-LAN lulus dengan L (sesi Wayland) sebagai Perangkat 1 atau 2 di GF-LAN.1-.5; batas tercatat ditulis di Bukti)
Waktu pelepasan per percobaan (AP; mentah / +200 ms):
Catatan/batas:
```
