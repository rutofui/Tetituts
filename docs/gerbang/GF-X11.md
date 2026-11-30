# GF-X11: Linux sesi X11, kedua peran, clipboard teks dan file

Status gerbang: belum dijalankan (tidak ada perangkat). Jangan ubah status sel matriks dari bukti lokal.

## Tujuan

Membuktikan adaptor X11 (`platform/linux/src/x11/`, status keluaran awal `adaptor-terkompilasi`) pada PC Linux nyata dengan sesi X11 untuk kedua peran: capture (grab pointer/keyboard + gerak mentah XInput2) di pengendali, injeksi XTest di tujuan, monitor RandR, sesi/daya lewat logind, serta clipboard teks (`UTF8_STRING`) dan daftar berkas (`text/uri-list` dan format salin pengelola berkas). Kriteria bersumber dari plan asal bagian 4, 5, 6 (pemulihan input) dan 8. Rute: `lan`. Sesi Wayland tidak termasuk (lihat GF-WL).

## Mekanisme x11 yang diuji (koreksi dari WS-71)

Bagian ini menggantikan asumsi lama "event mentah XI2 tidak terpengaruh grab". Yang diukur di Xvfb (Docker, bukan perangkat nyata; rincian WS-71 sub-tugas B) dan karena itu menjadi hipotesis yang GF-X11.2 konfirmasi di Xorg nyata:

- **Raw XI2 dan grab.** Selama ada grab aktif pada master device (`GrabKeyboard`/`GrabPointer`, atau `XIGrabDevice`), server membungkam raw event XI2 milik MASTER; raw event milik SLAVE (`deviceid == sourceid`) tetap sampai. Capture memilih `XIAllDevices` pada root dan hanya memakai salinan slave (salinan master dibuang agar tidak ganda), di `Observe` maupun `Suppress`. Konsekuensi yang diuji: gerak mentah tidak berhenti di tepi layar dan chord darurat tetap terdeteksi saat grab aktif.
- **Penyaringan injeksi XTEST sendiri.** Karena capture membaca slave, slave "Virtual core XTEST pointer/keyboard" (jalur injeksi `inject::Sink`) ikut terbaca. Adaptor membuang event slave XTEST selama penanda injeksi proses ini aktif: sampai 200 ms sejak injeksi terakhir (penanda tidak diperpanjang selama tuts/tombol masih tertahan; tiap Down/Up sendiri ditandai sebelum dikirim). Dengan demikian GF-X11.2 "event hasil injeksi sendiri tidak dicapture ulang" ditangani adaptor, bukan server. Batas yang diketahui: (i) injeksi XTEST klien lain (`xdotool`, `onboard`) dalam jendela waktu yang sama ikut terbuang; (ii) slave XTEST dikenali sekali saat start (tanpa menangani `XI_HierarchyChanged`); (iii) bila utas capture tertinggal lebih dari 200 ms (beban berat), injeksi sendiri dapat tercapture ulang; (iv) input fisik (slave non-XTEST) tidak terpengaruh.
- **Batas capture di `Suppress`.** Tuts media (`XF86Audio*` dan sejenisnya) ikut ditelan `GrabKeyboard` tetapi tidak diteruskan ke tujuan (tanpa padanan HID usage K-1). Gesture/multitouch XI2 tidak ditangkap (hanya pointer master); pointer emulasi layar sentuh ikut tergrab. Ini batas yang dicatat, bukan kegagalan gerbang.

## Perangkat dan prasyarat

| Butir | Syarat |
|---|---|
| Perangkat | 1 PC Linux sesi X11 (L) + 1 perangkat pendamping P di LAN yang sama (OS apa pun dengan build yang sudah dikenal baik, termasuk PC Linux kedua; OS dan versinya dicatat; pilih P sehingga tabel "Pasangan berarah" di [README.md](README.md) terisi) + 1 perangkat ketiga C (OS apa pun) WAJIB untuk Broadcast ke subset (GF-X11.11). L menjadi tujuan lalu pengendali. Banyak tujuan dan alur lewat hub: GF-LAN.9 (`X-MULTI-3`). Untuk monitor ganda: L dengan dua monitor (opsional, dicatat bila tidak ada). |
| OS | Distro, versi, kernel, desktop environment dan pengelola berkas (mis. Nautilus, Dolphin, Thunar, Nemo, PCManFM) dicatat. Sesi diperiksa: `echo $XDG_SESSION_TYPE` mengeluarkan `x11` dan `loginctl show-session "$XDG_SESSION_ID" -p Type`. Bila sesi Wayland dengan XWayland, itu BUKAN sesi X11 untuk gerbang ini. |
| Paket bangun | Paket pengembangan Tauri 2 untuk Linux (webkit2gtk 4.1, gtk3, appindicator, rsvg, openssl), toolchain Rust, kompiler C. Daftar paket yang dipakai dicatat. |
| Sesi | Sesi desktop yang sudah masuk dan terbuka. Layar kunci dan sleep diuji lewat logind (GF-X11.9). |
| Sesi kedua | Siapkan SSH/tty lain (Ctrl+Alt+F3) untuk `kill` bila grab input mengunci sesi (R-2). |
| Firewall | Izinkan port aplikasi (`--port`) pada LAN; catat aturan `ufw`/`firewalld` yang diubah. |
| Git | Hash commit build dicatat. |

## Langkah 0: bangun dan luncurkan

Di L, root repo:

1. Bangun aplikasi desktop tanpa `dev-hooks` dan tanpa fitur `wayland` (sesi X11 tidak butuh):
   ```sh
   cargo build --locked --release --manifest-path desktop/Cargo.toml
   ```
2. Luncurkan dengan profil terpisah (`--profile`/`--port` selalu tersedia, bukan kait uji):
   ```sh
   desktop/target/release/tetituts-desktop --profile gf --port 47100
   ```
3. Pastikan adaptor NATIVE X11 terpilih, bukan komponen nol atau tiruan:
   - a. Pemilih backend (`platform/linux/src/lib.rs`): `XDG_SESSION_TYPE=x11` memilih X11; bila kosong, `WAYLAND_DISPLAY` ada memilih Wayland, selain itu `DISPLAY` ada memilih X11; sesi Wayland tanpa fitur `wayland` memberi komponen nol (tidak jatuh ke XWayland). Catat nilai `XDG_SESSION_TYPE`, `DISPLAY`, `WAYLAND_DISPLAY` pada peluncuran.
   - b. Tidak ada berkas `dev-hooks-active.json` di direktori profil `gf` dan tidak ada variabel `TETITUTS_*` pada peluncuran.
   - c. Setelah pairing (GF-X11.1), kemampuan yang dilaporkan L (`Hello.caps`, label dukungan di UI peer P) memuat `CONTROL_SOURCE`, `CONTROL_TARGET`, `POINTER_ABSOLUTE`, `CLIP_TEXT`, `CLIP_FILES`, `FILE_RECEIVE`, `FILE_SEND`, `BROADCAST_TARGET`. Kosong = komponen nol = Langkah 0 gagal. Penampil kemampuan di UI: menunggu WS-40 (`runtime.rs` memanggil `platform_linux::adapters()`) dan WS-53 (label dukungan); sampai ada, bukti = log diagnostik adaptor terpilih dari WS-40 (nama berkas/jalur: menunggu WS-40).
   - d. Uji-diri: tidak ada `--self-test` untuk Linux (K-9 hanya macOS); tidak ada uji-diri yang diklaim di sini. Bila WS-71/WS-40 menambahkannya, catat nama mode di lembar hasil (menunggu WS-71/WS-40).
   - e. Akses X: `xdpyinfo | head` dan `xinput list` berhasil; ekstensi XTEST, XInputExtension, RANDR hadir (`xdpyinfo -ext all | grep -E "XTEST|XInputExtension|RANDR"`).
   - f. Grab bekerja: saat Mode kendali dimulai (GF-X11.2), mouse/keyboard fisik L tidak mengenai aplikasi lokal (bukti hook/grab aktif).

## Langkah uji

L -> P = L pengendali, P tujuan. P -> L = P pengendali, L tujuan.

- **GF-X11.1 Pairing dan izin.** Pairing kode 6 digit dengan P; konfirmasi di kedua sisi; izin kendali, Broadcast, clipboard, file per arah. Hasil: saling online.
- **GF-X11.2 Capture dan kendali (L -> P).** Lintasi tepi, ketik 200 karakter acak ke aplikasi P, klik, klik ganda, scroll, seret-seleksi, tombol tambahan, modifier (Shift, Ctrl, Alt, Super, AltGr bila ada). Hasil: L tidak menerima input lokal selama kendali (grab menahan); P menerima tepat sekali; tidak ada tuts bocor; gerak relatif mentah XInput2 tidak berhenti saat pointer menyentuh tepi layar L dan chord darurat tetap terdeteksi selama grab aktif (konfirmasi mekanisme slave XI2, bagian "Mekanisme x11 yang diuji"); event hasil injeksi sendiri tidak dicapture ulang (penyaringan XTEST adaptor): uji dengan L sebagai pengendali sambil L juga disuntik (mis. dua sesi kendali bergantian), dan ulangi di bawah beban CPU tinggi, catat bila ada gema. Uji kontrol: injeksi dari proses lain (`xdotool key a` di luar jendela 200 ms injeksi sendiri) TERCAPTURE sebagai input. Catat sebagai batas (tidak menggagalkan): tuts media (mis. `XF86AudioMute`) ditelan di Suppress tetapi tidak sampai ke P; gesture/multitouch tidak ditangkap.
- **GF-X11.3 Injeksi XTest (P -> L).** Kendalikan L dari P: ketik 200 karakter acak ke editor teks, klik, klik ganda, scroll (arah benar), `MoveTo` absolut di empat sudut dan tengah (monitor tunggal dulu). Hasil: tepat satu kali per tuts; selisih posisi <= 1 px (alat baca posisi kursor, mis. `xdotool getmouselocation`, atau tangkapan layar berpenanda piksel); modifier benar; tuts tak terpetakan dilaporkan (hitungan), bukan crash; pada jendela XWayland/Wayland native bila sesi campuran, catat (penolakan XWayland dipertahankan).
- **GF-X11.4 Modifier dan pengulangan tuts.** Tahan modifier (Shift/Ctrl/Alt/Super) saat melintasi tepi dan dilepas: nol tuts tersangkut di kedua sisi; pengulangan tuts di tujuan mengikuti jeda dan laju sistem dan berhenti pada `Up`; `xset q` dan `xinput` setelah uji menunjukkan tidak ada tuts/tombol tertahan (catat hasil).
- **GF-X11.5 Pelepasan input.** (a) Chord darurat bawaan (Ctrl+Alt+Shift+Escape) saat kendali aktif dengan Ctrl + tombol mouse ditahan: kembali lokal, semua dilepas di P; ukur. (b) **Ambil alih** di tujuan. (c) Bunuh proses di L (`kill -9`) saat Ctrl dan tombol ditahan: tujuan P melepas semuanya; grab dilepas otomatis oleh X server saat klien mati; input lokal L pulih; ukur. (d) Putus jaringan L tanpa menutup aplikasi: sama. (e) Server X tidak merespons (mis. `kill -STOP` pada proses aplikasi atau beban berat): pemulihan sesuai desain (grab dilepas/`ForceLocal`), tidak terkunci; catat. (f) Cek kait `held.rs`: setelah cleanup tidak ada tuts/tombol tertahan di L sebagai tujuan.
- **GF-X11.6 Monitor (RandR).** Identifikasi menyorot monitor yang benar (id = nama keluaran RandR); tata letak sesuai `xrandr`; monitor kedua (bila ada): kursor melintas hanya pada segmen aktif; ubah resolusi/posisi dengan `xrandr` saat terhubung: tata letak diperbarui; cabut/sambung keluaran: tanpa crash; skala (HiDPI) dicatat.
- **GF-X11.7 Clipboard teks.** Dua arah L <-> P: teks Unicode (beraksen, CJK, emoji, 1 MiB), salin cepat berturut-turut, tidak memantul; isi rahasia tidak diumumkan; kepemilikan clipboard setelah aplikasi sumber ditutup (selection CLIPBOARD tetap terbaca atau perilaku tercatat; pengelola clipboard desktop aktif dan nonaktif dibandingkan); tempel teks dari P ke aplikasi di L (aplikasi GTK, Qt, terminal).
- **GF-X11.8 Clipboard file.** Sebelum run, tulis di lembar hasil daftar pengelola berkas yang DITARGETKAN (minimal satu; disarankan bawaan DE yang dipakai). Salin berkas di pengelola berkas yang ditargetkan (multi-file, folder bertingkat, file kosong, nama Unicode, nama bentrok) di L -> tempel di P; dan P -> L tempel di pengelola berkas L. Hasil: "Menyiapkan file. Clipboard lokal masih aktif" lalu "Siap ditempel"; daftar muncul sebagai `text/uri-list` dan format pengelola berkas (mis. `x-special/gnome-copied-files`, `application/x-kde-cutselection`) yang dibaca pengelola berkas yang dicoba (catat tiap pengelola: Nautilus/Dolphin/Thunar/...: lulus/gagal); URL menunjuk cache L (bukan berkas sumber); hash identik; salin baru di tengah transfer membatalkan; cabut izin membersihkan.
- **GF-X11.9 Sleep dan lock (X-SLEEPLOCK-linux).** (a) L tujuan: kunci layar (mis. `loginctl lock-session`) dan buka kunci saat kendali aktif dan Ctrl ditahan: tuts dilepas, tidak ada input diterapkan ke layar kunci, pulih sesuai desain. (b) L tujuan: tidur (`systemctl suspend`) lalu bangun: sama; izin tetap. (c) L pengendali: kunci/tidur saat kendali aktif: kembali lokal; P tidak punya tuts tersangkut; grab pulih setelah bangun. (d) Logout dan masuk kembali: dicatat.
- **GF-X11.10 File transfer dan zona drop.** Jatuhkan berkas ke panel tujuan di L dan di P (zona drop; dari pengelola berkas ke jendela aplikasi, tercatat pengelola apa); multi-file, folder bertingkat, file kosong, nama Unicode, konflik nama (ganti nama, lewati), batal, sumber berubah; file 1 GiB lewat IP, SHA-256 identik (`sha256sum`); nama dengan karakter yang tak sah di OS lain (dikirim dari Windows) dicatat.
- **GF-X11.11 Broadcast ke subset (peran pengendali, butuh C).** L pengendali dengan dua tujuan P dan C. (a) Broadcast ke {P} saja, ketik 100 karakter acak ke editor di semua tujuan: P menerima 100 karakter tepat sekali, C menerima 0. (b) Broadcast ke {P, C}: keduanya menerima 100 karakter identik. (c) Hentikan Broadcast: 0 tuts tersangkut di tujuan mana pun (`xev` atau penampil input mentah). Tanpa C: `belum dikerjakan`.

## Nilai yang dicatat

| Nilai | Satuan/format | Langkah |
|---|---|---|
| Hash commit; distro, kernel, DE, pengelola berkas, versi X server; OS/model P | teks | 0 |
| `XDG_SESSION_TYPE`, `DISPLAY`, `WAYLAND_DISPLAY` | teks | 0 |
| Caps yang dilaporkan L (`Hello.caps`) | daftar | 0 |
| Tuts hilang/ganda dari 200 karakter, kedua arah | bilangan | 2, 3 |
| Selisih posisi absolut 4 sudut + tengah | piksel | 3, 6 |
| Tuts/tombol tertahan setelah uji | bilangan (target 0) | 4, 5 |
| Event gema injeksi sendiri (tanpa beban / dengan beban); kontrol injeksi proses lain tercapture (ya/tidak); tuts media di Suppress sampai ke P (ya/tidak, batas) | bilangan; ya/tidak | 2 |
| Waktu pelepasan dan kembali lokal: chord darurat, Ambil alih, bunuh proses, jaringan putus, X tak merespons, tidur, kunci; angka mentah dan + 200 ms | ms, menurut AP ([README.md](README.md), "Aturan ukur pelepasan") | 5, 9 |
| Hasil RandR: monitor teridentifikasi, selisih posisi per monitor, perubahan `xrandr` | tabel | 6 |
| Karakter diterima per tujuan saat Broadcast (a)/(b) | bilangan | 11 |
| Input lama diterapkan setelah lease berakhir | bilangan (target 0) | 5, 9 |
| Hasil clipboard per pengelola berkas (format dibaca, lulus/gagal) | tabel | 8 |
| Hash SHA-256 dan waktu (1 GiB), status clipboard | hex, detik | 8, 10 |

## Kriteria lulus

Semua syarat berikut, kedua peran:
- Langkah 0 terpenuhi (build tanpa kait, adaptor X11 native terpilih, kemampuan terisi, sesi benar-benar X11).
- GF-X11.2/3/4: 0 tuts hilang/ganda; 0 kebocoran ke aplikasi lokal; selisih posisi absolut <= 1 px; 0 tuts tersangkut. GF-X11.2 tambahan: 0 event gema dari injeksi sendiri (tanpa dan dengan beban CPU); kontrol injeksi proses lain tercapture; chord darurat terdeteksi saat grab aktif. Gema hanya di bawah beban dicatat sebagai batas (iii) bagian "Mekanisme x11 yang diuji" dan tidak menaikkan sel.
- GF-X11.5/9: pada tiap percobaan, semua tuts/tombol milik sesi dilepas dan pengendali kembali lokal dengan waktu terukur + 200 ms ≤ 2 detik menurut AP (acuan = aksi pemicu; [README.md](README.md), "Aturan ukur pelepasan"); 0 input lama setelah lease dinonaktifkan; chord darurat dan Ambil alih bekerja; input lokal L pulih setelah crash/ketidakresponsan X.
- GF-X11.6: Identifikasi menyorot monitor yang benar pada 100 % keluaran; tata letak sama dengan `xrandr --listmonitors`; `MoveTo` di sudut tiap monitor selisih <= 1 px; 0 lintasan di luar segmen aktif; setelah `xrandr` mengubah resolusi/posisi, tata letak diperbarui ≤ 5 detik; 0 crash saat keluaran dicabut/disambung. Tanpa monitor kedua: bagian multi-monitor `belum dikerjakan` dan sel `linux/target/inject/lan` tidak naik.
- GF-X11.7/8/10: teks identik dan tidak memantul; hash berkas sumber = tujuan; tidak ada berkas parsial. Untuk GF-X11.8: tempel berkas bekerja (hash identik, kedua arah) pada SEMUA pengelola berkas yang ditargetkan di lembar hasil; Bukti sel `linux/both/clipboard_files/lan` menyebut persis pengelola yang terbukti. Pengelola lain yang dicoba dan gagal dicatat sebagai batas di Bukti; batas tidak menaikkan sel.
- GF-X11.11: (a) P 100/100 karakter, C 0 karakter; (b) P dan C 100/100 karakter identik; (c) 0 tuts tersangkut.
- Tes yang melewati dirinya (`cargo test`, Xvfb, cek silang) bukan bukti gerbang. Langkah yang tidak dapat dijalankan dicatat `belum dikerjakan` dan butir/sel terkait tidak ditutup.

## Sel matriks yang ditutup

Rujuk `docs/matriks-kemampuan.md` (Aturan 3). Sel tertutup hanya bila semua langkah yang tercantum untuk sel itu `lulus` di GF-X11 (yang berjalan di rute `lan`) DAN GF-LAN lulus dengan sekurangnya satu PC Linux sesi X11 sebagai Perangkat 1 atau 2 di GF-LAN.1-.5 (peserta, matriks Aturan 3b; GF-LAN.9 saja tidak dihitung). Fitur tidak perlu diulang di GF-LAN. Batas tercatat tidak menaikkan sel. Os sel = `linux` (sesi X11).

| Sel grid | Ditutup oleh langkah |
|---|---|
| `linux/controller/capture/lan` | GF-X11.2, .4, .5 |
| `linux/target/inject/lan` | GF-X11.3, .4, .5, .6 |
| `linux/both/clipboard_text/lan` | GF-X11.7 |
| `linux/both/clipboard_files/lan` | GF-X11.8 |
| `linux/both/file_transfer/lan` | GF-X11.10 |
| `linux/both/drop_zone/lan` | GF-X11.10 |
| `linux/controller/broadcast/lan` | GF-X11.11 (wajib perangkat ketiga; tanpa itu sel tidak naik) |
| `linux/both/drag_native/lan` | TIDAK di sini; ditutup GF-DRAG (per arah); status awal `belum dikerjakan` |

Butir Tabel B: `X-SLEEPLOCK-linux` (GF-X11.9). Sel `linux/*/*/tailscale` dan `linux/*/*/ble` ditutup GF-TS dan GF-BLE yang mengulang subset fitur dengan Linux X11 sebagai peserta (GF-BLE juga bergantung pada adaptor BLE Linux, `platform/ble`).

## Bila gagal

Catat langkah, distro/DE/pengelola berkas, versi X server, nilai variabel sesi, hash build, log aplikasi (tanpa isi clipboard/ketikan/nama berkas pribadi), rekaman layar, dan apakah input tersangkut. Butir gerbang menjadi `gagal`; Status gerbang sel terkait tetap `menunggu-gerbang` dengan kolom Bukti berisi "GF gagal <tanggal>, lembar hasil", tanpa klaim parsial. Kegagalan P1 (input bocor/tersangkut, berkas rusak, kebocoran data) menjadi tiket prioritas tertinggi; ulangi blok terkait setelah perbaikan.

## Lembar hasil

```
GF-X11 hasil
Tanggal:                 Penguji:
Commit (git rev-parse HEAD):
PC Linux L: distro / kernel / DE / pengelola berkas / X server / monitor:
XDG_SESSION_TYPE=      DISPLAY=      WAYLAND_DISPLAY=
Perangkat P: OS+versi / build:
Perangkat ketiga C (wajib untuk .11): OS / build
Pengelola berkas yang ditargetkan (ditulis sebelum run):
Rute: lan   Jaringan:
Langkah 0:  build tanpa dev-hooks [ ]  dev-hooks-active.json tidak ada [ ]  caps L terisi [ ]  XTEST/XI2/RANDR ada [ ]  grab menahan input lokal [ ]
Hasil per langkah (lulus | gagal | terblokir-manusia (H-n) | belum dikerjakan), L->P / P->L:
 .1  .2  .3  .4  .5(a-f)  .6  .7  .8 (per pengelola berkas: )  .9(a-d)  .10  .11
Nilai (lihat tabel "Nilai yang dicatat"):
Bukti/log (jalur berkas, rekaman):
Butir Tabel B: X-SLEEPLOCK-linux = ___
Sel grid: tiap sel pada tabel di atas = lulus-gerbang | menunggu-gerbang (lulus-gerbang hanya bila GF-LAN juga lulus dengan L (sesi X11) sebagai Perangkat 1 atau 2 di GF-LAN.1-.5; batas tercatat ditulis di Bukti)
Waktu pelepasan per percobaan (AP; mentah / +200 ms):
Catatan/batas:
```
