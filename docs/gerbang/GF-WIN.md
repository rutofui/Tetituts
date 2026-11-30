# GF-WIN: Windows sebagai pengendali dan tujuan

Status gerbang: belum dijalankan (tidak ada perangkat). Jangan ubah status sel matriks dari bukti lokal.

## Tujuan

Membuktikan adaptor Windows (`platform/windows`, status keluaran awal `adaptor-terkompilasi`) pada PC Windows nyata untuk kedua peran: capture (hook tingkat rendah, mode tahan) di pengendali, `SendInput` di tujuan, DPI campuran, batas UIPI, clipboard teks dan daftar berkas, penerima file (staging, pindah tanpa-menimpa, penolakan reparse point), serta sleep/lock. Kriteria bersumber dari plan asal bagian 4, 5, 6 (pemulihan input) dan 8. Rute: `lan`.

## Perangkat dan prasyarat

| Butir | Syarat |
|---|---|
| Perangkat | 1 PC Windows (W) + 1 perangkat pendamping P di LAN yang sama (OS apa pun dengan build yang sudah dikenal baik, termasuk PC Windows kedua; OS dan versinya dicatat; pilih P sehingga tabel "Pasangan berarah" di [README.md](README.md) terisi) + 1 perangkat ketiga C (OS apa pun) WAJIB untuk Broadcast ke subset (GF-WIN.11). W menjadi tujuan lalu pengendali. Banyak tujuan dan alur lewat hub: GF-LAN.9 (`X-MULTI-3`). Untuk DPI campuran: W dengan dua monitor berskala berbeda (mis. 100% + 150% atau 200%). Untuk X-WIN-UIPI dan penerima file: akun dengan hak admin untuk membuka jendela ber-elevasi. |
| OS | Windows 10 atau 11, versi dan build dicatat (`winver`). Runtime WebView2 terpasang (prasyarat aplikasi Tauri). |
| Alat bangun | Rust toolchain `stable-x86_64-pc-windows-msvc` dan Visual Studio Build Tools (beban kerja C++). Build asli di W, bukan cek silang (cek silang hanya memberi status `adaptor-terkompilasi`). |
| Sesi | Sesi desktop pengguna yang sudah masuk dan terbuka. Layar login/UAC (secure desktop) tidak dapat dikendalikan; itu diuji sebagai batas (GF-WIN.8). |
| Sesi kedua | Siapkan cara membunuh proses dari luar (RDP/SSH/PowerShell lain, atau Ctrl+Alt+Del lalu Task Manager) sebelum uji capture, bila input lokal terkunci. |
| Firewall | Izinkan aplikasi pada jaringan Privat; catat dialog Windows Defender Firewall yang muncul dan pilihannya. |
| Git | Hash commit build dicatat. |

## Langkah 0: bangun dan luncurkan

Di W (PowerShell, root repo):

1. Bangun aplikasi desktop tanpa `dev-hooks`:
   ```powershell
   cargo build --locked --release --manifest-path desktop\Cargo.toml
   ```
   (Installer bertanda tangan milik GF-DIST; gerbang ini memakai biner hasil build.)
2. Luncurkan dengan profil terpisah (`--profile` dan `--port` selalu tersedia, bukan kait uji):
   ```powershell
   desktop\target\release\tetituts-desktop.exe --profile gf --port 47100
   ```
3. Pastikan adaptor NATIVE Windows terpilih, bukan komponen nol (kerangka) atau tiruan:
   - a. Tidak ada berkas `dev-hooks-active.json` di direktori profil `gf` dan tidak ada variabel `TETITUTS_*` pada lingkungan peluncuran (build `dev-hooks` tidak dipakai di gerbang ini). Bila ada, hentikan.
   - b. Setelah pairing (GF-WIN.1), kemampuan yang dilaporkan W (`Hello.caps`, tampil sebagai label dukungan di UI peer P) memuat `CONTROL_SOURCE`, `CONTROL_TARGET`, `POINTER_ABSOLUTE`, `CLIP_TEXT`, `CLIP_FILES`, `FILE_RECEIVE`, `FILE_SEND`, `BROADCAST_TARGET`. Kemampuan kosong atau tidak terisi = komponen nol terpilih = Langkah 0 gagal. Penampil kemampuan di UI: menunggu WS-40 (cabang `cfg` `runtime.rs` memanggil `platform_windows::adapters()`) dan WS-53 (label dukungan). Sampai itu ada, bukti = log diagnostik adaptor terpilih dari WS-40 (nama berkas/jalur: menunggu WS-40).
   - c. Uji-diri: tidak ada mode `--self-test` untuk Windows (K-9 hanya macOS). Tidak ada uji-diri yang boleh diklaim di sini; bila WS-70/WS-40 menambahkannya, ganti butir ini dan catat nama mode di lembar hasil (menunggu WS-70/WS-40).
   - d. Hook terpasang: saat Mode kendali dimulai (GF-WIN.2), mouse/keyboard fisik W berhenti mengenai aplikasi lokal (mode tahan); itu bukti hook aktif, bukan sekadar lolos kompilasi.

## Langkah uji

W -> P = W pengendali, P tujuan. P -> W = P pengendali, W tujuan. Catat DPI/skala tiap monitor dan layout keyboard W.

- **GF-WIN.1 Pairing dan izin.** Pairing kode 6 digit dengan P dari UI; kode sama di kedua layar, konfirmasi di kedua sisi; atur izin kendali, Broadcast, clipboard, file per arah. Hasil: saling online; firewall tidak memblokir.
- **GF-WIN.2 Capture dan kendali (W -> P).** Susun tata letak, lintasi tepi, ketik 200 karakter acak ke aplikasi di P, klik, klik ganda, scroll, seret-seleksi, tombol tambahan. Hasil: W tidak menerima input lokal saat kendali aktif (hook menahan); P menerima tepat sekali; tidak ada kebocoran tuts ke aplikasi lokal W; event hasil injeksi sendiri tidak dicapture ulang (tidak ada gema). Tambahan (butir WS-70, semua belum pernah dijalankan di Windows): (a) **Pemulihan kursor sistem:** bunuh proses Tetituts (Task Manager) saat `Suppress`, jalankan ulang aplikasi: kursor sistem kembali terlihat (`SPI_SETCURSORS` dipanggil saat `start`, `shutdown` dan `Drop`; proses yang dibunuh pulih pada start berikutnya, bukan seketika). (b) **Kecepatan kursor di tujuan:** `Motion` dikirim dalam piksel logis; gerakkan mouse fisik jarak yang sama pada pengendali berskala 100%, 150% dan 200% dan ukur perpindahan kursor di tujuan: sama pada ketiganya (catat angka). (c) **Delta berakselerasi:** delta capture berasal dari posisi hook dikurangi jangkar (berakselerasi, varian T-3; TANPA Raw Input); catat apakah gerak terasa/terukur berbeda dari gerak mentah dan apakah posisi `pt` saat event ditelan berperilaku sesuai asumsi (belum terbukti). (d) **Jendela ber-elevasi dan pena/sentuh:** saat `Suppress`, letakkan terminal admin di depan, lalu ulangi dengan input pena/sentuh; catat apakah terjadi `ForceLocal(TapTimeout)` atau pemasangan ulang hook (deteksi hook dicopot lewat `GetLastInputInfo` terhadap waktu callback hook terakhir, ambang 1,5 detik) dan apakah input lokal pulih tanpa terkunci.
- **GF-WIN.3 SendInput (P -> W).** Dari P kendalikan W: ketik 200 karakter acak ke Notepad, klik, klik ganda, scroll (1/120 takik, arah benar), `MoveTo` absolut di empat sudut dan tengah pada desktop virtual (monitor tunggal dulu). Hasil: tepat satu kali per tuts; posisi absolut selisih <= 1 px di empat sudut dan tengah (dibaca dengan alat baca posisi kursor atau tangkapan layar berpenanda piksel); modifier benar (Shift, Ctrl, Alt, Win, tombol kiri/kanan).
- **GF-WIN.4 Chord darurat, hook dilepas sistem, pelepasan.** (a) Chord darurat bawaan (Ctrl+Alt+Shift+Escape) saat kendali aktif dengan Ctrl dan tombol mouse ditahan: kendali kembali ke W, semua tuts/tombol dilepas di P, ukur waktu. (b) **Ambil alih** di P. (c) Bunuh proses W (Task Manager) saat Ctrl dan tombol ditahan: P melepas semuanya; ukur. (d) Putus jaringan W (nonaktifkan adaptor jaringan) tanpa menutup aplikasi: sama. (e) Beban CPU tinggi di W selama capture (mis. proses sibuk): hook tidak dilepas sistem; bila dilepas (`LowLevelHooksTimeout`), `ForceLocal` dan input lokal pulih tanpa terkunci; catat. Deteksi hook dicopot di adaptor memakai `GetLastInputInfo` terhadap callback terakhir (bukan suntikan event ber-TAG, T-7); terapkan juga uji GF-WIN.2(d) di atas. (f) Watchdog capture sesuai nilai bawaan produk (D-20), diukur; tidak memakai `TETITUTS_CAPTURE_MAX_SECS` (hanya build `dev-hooks`).
- **GF-WIN.5 DPI campuran (X-WIN-DPI).** W dengan dua monitor berskala berbeda (mis. 100% + 150%, lalu 100% + 200%, dan susunan monitor di kiri, kanan, atas, serta satu monitor berskala berbeda yang rata kanan/bawah dengan offset, mis. 4K 200% di bawah monitor lain rata kanan: kursor melintas di seluruh tepi bersama): Identifikasi menyorot monitor yang benar; susunan logis tata letak (D-11) mempertahankan ketetanggaan dan tanpa tumpang tindih; kursor melintas antar-monitor W lurus secara logis; `MoveTo` di sudut tiap monitor tepat (selisih <= 1 px dalam piksel fisik monitor itu); lintasi tepi dari/ke P pada tiap monitor; ubah skala (Pengaturan > Tampilan) saat terhubung: tata letak diperbarui; cabut/sambung monitor: posisi tersimpan, jalur aktif hanya saat tersedia, tanpa crash. Ulangi dalam kedua peran. Susunan uji nyata tambahan (butir WS-70; angka batas di bawah dari tes acak di host, bukan dari Windows): (a) tiga monitor sebaris dengan monitor tengah 125% (mis. 1920x1080@100% | 2560x1440@125% primer | 1920x1080@100%): kursor melintas A -> B -> C dan kembali tanpa tertahan di tepi kanan B. (b) laptop di bawah dua monitor eksternal (laptop 200% primer, tiap monitor menutupi setengah laptop): kursor naik dari laptop ke kedua monitor dan turun lagi. (c) editor tata letak tidak menampilkan celah antar-monitor Windows itu. (d) laptop + monitor tepat di atas + monitor di samping (mis. laptop 2880x1800@200% primer, monitor 2560x1440@125% tepat di atas laptop, monitor 1920x1080@100% di kiri laptop rata bawah): kursor naik dari laptop ke monitor atas di seluruh lebar tepi bersama, bergeser kiri ke monitor samping, dan kembali; editor tata letak menampilkan monitor atas menempel di atas laptop tanpa celah. Batas tercatat (menggantikan angka lama "acak n=3 6,4%, n=4 16,0%" yang berasal dari urutan penempatan yang mengabaikan kontak fisik): urutan penempatan kini mendahulukan monitor yang bersentuhan fisik; di tes acak host, ketetanggaan hilang pada n=3 0,08% dan n=4 0,9% (seed tes), 0,27% dan 1,46% (generator review). Sisa batas hanya pada siklus kontak tiga monitor: dua monitor + laptop di bawah yang menyentuh keduanya (16 dari 1232 kasus) dan laptop + monitor atas + monitor samping yang juga menyentuh monitor atas (11 dari 270). Susunan seperti itu dapat kehilangan satu tetangga; catat bila terjadi, sebagai batas (tidak menggagalkan, tidak menaikkan sel).
- **GF-WIN.6 UIPI (X-WIN-UIPI).** Pada W sebagai tujuan, buka jendela ber-elevasi (Command Prompt/Task Manager "Run as administrator") dan kendalikan dari P. Hasil yang dicari: input ke jendela ber-elevasi gagal di OS dan dilaporkan sebagai kegagalan dispatch (bukan diam-diam hilang), UI/diagnostik menyebutnya, tidak ada tuts tersangkut, tidak crash; input ke jendela non-elevasi tetap jalan. Catat apakah menjalankan Tetituts sebagai admin mengubahnya, dan apakah perilaku itu diterima sebagai batas yang didokumentasikan.
- **GF-WIN.7 Clipboard teks dan file.** Dua arah W <-> P. Teks: Unicode (beraksen, CJK, emoji, 1 MiB), salin cepat berturut-turut; tidak memantul; isi rahasia (pengelola kata sandi) tidak diumumkan. File: salin di Explorer W (multi-file, folder bertingkat, file kosong, nama Unicode, nama bentrok) -> status "Menyiapkan file. Clipboard lokal masih aktif" lalu "Siap ditempel", tempel di Explorer P (atau pengelola berkas P) ke folder kosong; hash identik; arah P -> W: tempel di Explorer W ke folder kosong, hash identik. Periksa URL/daftar berkas di clipboard W menunjuk cache W, bukan berkas sumber.
- **GF-WIN.8 Sleep, lock, secure desktop (X-SLEEPLOCK-windows).** (a) W tujuan: Win+L saat kendali aktif dan Ctrl ditahan, lalu buka kunci: tuts dilepas, tidak ada input diterapkan ke layar kunci, sesi pulih sesuai desain. (b) W tujuan: tidur lalu bangun: sama; izin tetap. (c) W pengendali: Win+L / tidur saat kendali aktif: kembali ke lokal, tidak ada tuts tersangkut di P; hook terpasang ulang setelah bangun. (d) Secure desktop (UAC prompt, Ctrl+Alt+Del): perilaku dicatat; tidak ada tuts tersangkut. (e) Logout dan masuk kembali saat aplikasi berjalan di tray: dicatat. (f) Modern Standby (S0ix; T-15 di `docs/kontrak/kecocokan-port.md` bagian 5) bila W mendukungnya (`powercfg /a` menyebut "Standby (S0 Low Power Idle)"; catat keluarannya): W tujuan masuk standby lewat tombol daya/tutup laptop saat Ctrl ditahan; `PBT_APMSUSPEND` mungkin tidak datang. Catat apakah pelepasan tetap terjadi (diukur menurut AP) dan apakah sesi pulih setelah bangun. Catat secara khusus apakah `PBT_APMSUSPEND`/`PBT_APMRESUME*` terkirim pada mesin itu (adaptor hanya memetakan tidur dari pesan tersebut; pemetaan layar mati ke `WillSleep` sengaja DIHAPUS, T-14), dan bahwa layar mati karena idle (tanpa tidur) TIDAK mengunci kendali atau menghasilkan penolakan `Locked`. Tanpa dukungan Modern Standby: `belum dikerjakan` dengan keluaran `powercfg /a`.
- **GF-WIN.9 Penerima file (X-WIN-RECEIVER).** Kirim ke W (zona drop dan transfer langsung) berkas dan folder dengan: nama dengan karakter yang tak sah di Windows dari sumber Mac/Linux (`<>:"|?*`, nama berakhiran titik/spasi, nama terpesan `CON`, `NUL`, `COM1`), path lebih panjang dari 260 karakter, nama yang hanya beda huruf besar/kecil (volume tak peka huruf), Unicode ternormalisasi beda, folder tujuan tanpa izin tulis atau dengan ACL ketat, folder tujuan di drive lain (staging harus di volume tujuan), folder tersinkron (OneDrive) bila ada, sumber berisi symlink/junction (harus diabaikan dengan pemberitahuan), tujuan berupa junction/reparse point (harus ditolak), disk penuh pada volume kecil, tujuan di folder Desktop/Documents yang dialihkan OneDrive (Known Folder Move; harus berhasil), tujuan berupa junction/symlink (harus ditolak), dan berkas yang sedang dipegang pemindai antivirus atau proses lain saat publish (entri tetap di staging, dialog `Conflict` muncul, tidak hilang; ulangi setelah berkas dilepas: berhasil). Catatan perilaku: hasil publish `Conflict` di Windows dapat berarti bentrok nama ATAU berkas sibuk/izin (`ERROR_ACCESS_DENIED`/`ERROR_SHARING_VIOLATION` yang menetap sesudah coba ulang), bukan hanya nama; UI saat ini menawarkan ganti nama/lewati. Coba ulang dibatasi anggaran total 2 detik per panggilan publish untuk semua entri (ukur: tidak ada publish yang menggantung > ~2 detik oleh coba ulang). Hasil: tiap kasus berakhir sebagai terbit-utuh dengan nama aman yang tercatat, atau ditolak bersih dengan pesan jelas; tidak ada berkas parsial; tidak ada menimpa tanpa persetujuan; operasi tidak keluar dari folder tujuan; hash utuh.
- **GF-WIN.10 File 1 GiB dan zona drop.** File 1 GiB W <-> P lewat IP, SHA-256 identik (`Get-FileHash`); jatuhkan berkas ke panel zona drop di W; folder penerimaan terpilih. Batal di tengah dan putus jaringan: tidak ada sisa.
- **GF-WIN.11 Broadcast ke subset (peran pengendali, butuh C).** W pengendali dengan dua tujuan P dan C. (a) Broadcast ke {P} saja, ketik 100 karakter acak ke editor di semua tujuan: P menerima 100 karakter tepat sekali, C menerima 0. (b) Broadcast ke {P, C}: keduanya menerima 100 karakter identik. (c) Hentikan Broadcast: 0 tuts tersangkut di tujuan mana pun (penampil input mentah). Tanpa C: `belum dikerjakan`.

## Nilai yang dicatat

| Nilai | Satuan/format | Langkah |
|---|---|---|
| Hash commit, versi Windows (`winver`), WebView2, versi OS/model P | teks | 0 |
| Caps yang dilaporkan W (`Hello.caps`) | daftar | 0 |
| Skala DPI dan susunan monitor | % dan denah | 5 |
| Tuts hilang/ganda dari 200 karakter, kedua arah | bilangan | 2, 3 |
| Selisih posisi absolut 4 sudut + tengah per monitor | piksel | 3, 5 |
| Waktu pelepasan dan kembali lokal: chord darurat, Ambil alih, bunuh proses, jaringan putus, tidur, kunci, Modern Standby; angka mentah dan + 200 ms | ms, menurut AP ([README.md](README.md), "Aturan ukur pelepasan") | 4, 8 |
| Karakter diterima per tujuan saat Broadcast (a)/(b) | bilangan | 11 |
| Input lama diterapkan setelah lease berakhir | bilangan (target 0) | 4, 8 |
| Hasil input ke jendela ber-elevasi, pesan galat | teks | 6 |
| Hash SHA-256 dan waktu (1 GiB), status clipboard | hex, detik | 7, 10 |
| Tabel kasus penerima: nama masuk, hasil (terbit/ditolak), pesan | teks | 9 |

## Kriteria lulus

Semua syarat berikut, kedua peran:
- Langkah 0 terpenuhi (build tanpa kait, adaptor native terpilih, kemampuan terisi).
- GF-WIN.2/3: 0 tuts hilang/ganda; 0 kebocoran ke aplikasi lokal pengendali; selisih posisi absolut <= 1 px; modifier benar.
- GF-WIN.2 tambahan: kursor sistem terlihat kembali setelah proses dibunuh saat Suppress dan aplikasi dijalankan ulang; perpindahan kursor di tujuan sama pada pengendali 100/150/200%; hasil pengamatan butir (c) dan (d) dicatat (tidak ada ambang lulus/gagal selain input lokal pulih tanpa terkunci).
- GF-WIN.4/8: pada tiap percobaan, semua tuts/tombol milik sesi dilepas dan pengendali kembali lokal dengan waktu terukur + 200 ms ≤ 2 detik menurut AP (acuan = aksi pemicu; [README.md](README.md), "Aturan ukur pelepasan"); 0 input lama setelah lease dinonaktifkan; chord darurat dan Ambil alih bekerja; hook yang dilepas sistem menghasilkan `ForceLocal`, bukan kunci permanen.
- GF-WIN.5 (X-WIN-DPI): tidak ada lompatan kursor di batas monitor berskala berbeda; selisih posisi <= 1 px per monitor; tata letak tanpa tumpang tindih; tanpa crash saat skala/monitor berubah; pada susunan uji (a)-(d) kursor melintas seluruh tepi bersama tanpa tertahan dan editor tata letak tanpa celah. Kehilangan satu tetangga hanya pada siklus kontak tiga monitor yang tercatat sebagai batas (tidak menggagalkan, tidak menaikkan sel).
- GF-WIN.6 (X-WIN-UIPI): dari 20 tuts ke jendela ber-elevasi, 20 kegagalan dispatch terlapor (hitungan/diagnostik/UI; 0 hilang diam-diam); 0 tuts tersangkut; 0 crash; input ke jendela non-elevasi sesudahnya 0 hilang/ganda dari 50 karakter. Yang lulus adalah penanganan batas itu; input ke jendela admin sendiri TIDAK diklaim (batas tercatat tidak menaikkan sel; tulis "input ke jendela ber-elevasi: tidak didukung, UIPI" di Bukti `windows/target/inject/lan` dan `X-WIN-UIPI`).
- GF-WIN.7/9/10 (X-WIN-RECEIVER): hash sumber = tujuan; tidak ada berkas parsial, tidak ada menimpa tanpa izin, tidak ada keluar dari folder tujuan; reparse point (symlink/junction) ditolak; berkas yang dipegang proses lain berakhir `Conflict` di staging (bukan hilang) dan berhasil diulang setelah dilepas; tujuan OneDrive KFM berhasil. Folder terima Windows TIDAK ber-DACL privat (batas tercatat di kecocokan-port.md); tidak diuji sebagai kriteria.
- GF-WIN.11: (a) P 100/100 karakter, C 0 karakter; (b) P dan C 100/100 karakter identik; (c) 0 tuts tersangkut.
- Tes yang melewati dirinya (`cargo test`, cek silang) bukan bukti gerbang. Langkah yang tidak dapat dijalankan dicatat `belum dikerjakan` dan butir/sel terkait tidak ditutup.

## Sel matriks yang ditutup

Rujuk `docs/matriks-kemampuan.md` (Aturan 3). Sel tertutup hanya bila semua langkah yang tercantum untuk sel itu `lulus` di GF-WIN (yang berjalan di rute `lan`) DAN GF-LAN lulus dengan sekurangnya satu PC Windows sebagai Perangkat 1 atau 2 di GF-LAN.1-.5 (peserta, matriks Aturan 3b; GF-LAN.9 saja tidak dihitung). Fitur tidak perlu diulang di GF-LAN. Batas tercatat tidak menaikkan sel.

| Sel grid | Ditutup oleh langkah |
|---|---|
| `windows/controller/capture/lan` | GF-WIN.2, .4 |
| `windows/target/inject/lan` | GF-WIN.3, .4, .6 |
| `windows/both/clipboard_text/lan` | GF-WIN.7 |
| `windows/both/clipboard_files/lan` | GF-WIN.7 |
| `windows/both/file_transfer/lan` | GF-WIN.9, .10 |
| `windows/both/drop_zone/lan` | GF-WIN.10 |
| `windows/controller/broadcast/lan` | GF-WIN.11 (wajib perangkat ketiga; tanpa itu sel tidak naik) |
| `windows/both/drag_native/lan` | TIDAK di sini; ditutup GF-DRAG (per arah); status awal `belum dikerjakan` |

Butir Tabel B: `X-WIN-DPI` (GF-WIN.5), `X-WIN-UIPI` (GF-WIN.6), `X-WIN-RECEIVER` (GF-WIN.9), `X-SLEEPLOCK-windows` (GF-WIN.8). Sel `windows/*/*/tailscale` dan `windows/*/*/ble` ditutup GF-TS dan GF-BLE yang mengulang subset fitur dengan Windows sebagai peserta (GF-BLE juga bergantung pada adaptor BLE Windows, `platform/ble`).

## Bila gagal

Catat langkah, versi Windows dan DPI, hash build, log aplikasi (tanpa isi clipboard/ketikan/nama berkas pribadi), rekaman layar, dan apakah input tersangkut. Butir gerbang menjadi `gagal`; Status gerbang sel terkait tetap `menunggu-gerbang` dengan kolom Bukti berisi "GF gagal <tanggal>, lembar hasil", tanpa klaim parsial. Kegagalan P1 (input bocor/tersangkut, berkas rusak, kebocoran data) menjadi tiket prioritas tertinggi; ulangi blok terkait setelah perbaikan. Batas OS yang terbukti (mis. UIPI, Modern Standby) dicatat sebagai batas di Bukti, bukan disembunyikan; batas tidak menaikkan sel.

## Lembar hasil

```
GF-WIN hasil
Tanggal:                 Penguji:
Commit (git rev-parse HEAD):
PC Windows W: model / Windows (winver) / WebView2 / monitor (res, skala):
Perangkat P: OS+versi / build:
Perangkat ketiga C (wajib untuk .11): OS / build
Rute: lan   Jaringan:
Langkah 0:  build tanpa dev-hooks [ ]  dev-hooks-active.json tidak ada [ ]  caps W terisi [ ]  hook menahan input lokal [ ]
Hasil per langkah (lulus | gagal | terblokir-manusia (H-n) | belum dikerjakan), W->P / P->W:
 .1  .2  .3  .4(a-f)  .5  .6  .7  .8(a-f)  .9  .10  .11
Modern Standby: keluaran powercfg /a =            pelepasan terjadi? (AP ms)
Nilai (lihat tabel "Nilai yang dicatat"):
Tabel kasus penerima file (X-WIN-RECEIVER):
Bukti/log (jalur berkas, rekaman):
Butir Tabel B: X-WIN-DPI = ___  X-WIN-UIPI = ___  X-WIN-RECEIVER = ___  X-SLEEPLOCK-windows = ___
Sel grid: tiap sel pada tabel di atas = lulus-gerbang | menunggu-gerbang (lulus-gerbang hanya bila GF-LAN juga lulus dengan W sebagai Perangkat 1 atau 2 di GF-LAN.1-.5; batas tercatat ditulis di Bukti)
Waktu pelepasan per percobaan (AP; mentah / +200 ms):
Catatan/batas:
```
