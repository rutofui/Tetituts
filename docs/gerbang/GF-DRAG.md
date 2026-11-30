# GF-DRAG: drag native lintas layar, per arah

Status gerbang: belum dijalankan (tidak ada perangkat). Jangan ubah status sel matriks dari bukti lokal.

## Tujuan

Membuktikan, per arah, drag native: pengguna menahan tombol mouse fisik di pengelola berkas sumber, melintasi tepi ke layar tujuan, dan menjatuhkan berkas ke subfolder pilihan di pengelola berkas tujuan. Dua langkah dibuktikan terpisah (plan asal bagian 5): (1) Tetituts menerima muatan drag dari pengelola berkas sumber saat melintasi tepi; (2) Tetituts memulai drag native di tujuan selama tombol fisik yang sama masih ditahan. Transfer drag terikat ke satu tujuan, satu gesture, dan persetujuan yang masih berlaku. Zona drop (menjatuhkan berkas ke panel Tetituts) BUKAN bagian gerbang ini: ia adalah jalur sementara yang dibuktikan di gerbang OS (sel `drop_zone`) dan tidak menggantikan drag native.

Syarat rilis (Q-10, jawaban pengguna **(b)**): minimal SATU arah drag native LINTAS OS (asal dan tujuan beda OS) wajib lulus GF-DRAG sebelum rilis ke orang lain. Mac ke Mac saja tidak memenuhi syarat ini. Plan menyatakan terus terang bahwa tanpa itu permintaan "kirim file dengan drag lintas layar" belum dipenuhi.

## Perangkat dan prasyarat

| Butir | Syarat |
|---|---|
| Perangkat | Pasangan OS terkait per arah (dua perangkat fisik per arah, mouse fisik di pengendali). Mac ke Mac: 2 Mac. Lintas OS: 1 Mac + 1 PC Windows, dan/atau 1 Mac + 1 PC Linux sesi X11. Wayland: tidak ada (lihat di bawah). |
| Prasyarat gerbang | Gerbang OS pengendali dan tujuan sudah dijalankan pada build yang sama (kendali dasar, pairing, izin berbagi, folder penerimaan): GF-MAC2 / GF-WIN / GF-X11 yang relevan. |
| Kode | Drag native berada di balik `experimental.drag_native` (bawaan mati), dinyalakan di KEDUA perangkat. Ketersediaan kode per arah: **Mac ke Mac**: WS-75 (spike, keputusan lanjut) lalu WS-76; bila WS-75 memutuskan berhenti, arah ini `belum dikerjakan`. **Arah dengan Windows atau Linux X11**: WS-79 dan cabang Q-9; pengguna memilih Q-9(a) (kode ditulis di G-5 oleh WS-70/WS-71 hanya bila WS-75 "lanjut"; bila berhenti diperlakukan sebagai Q-9(b), WS-79 tertunda). Sampai kode ada, arah itu `belum dikerjakan` dan gerbang untuk arah itu tidak dijalankan (bukan `lulus`, bukan `gagal`). |
| Port drag | Port drag (tipe di `src/ports.rs`, bidang `Adapters`) hanya ada bila disetujui lewat prosedur perubahan kontrak setelah WS-75. Tanpa itu, build tidak memuat drag native. |
| Pengelola berkas | Sumber: Finder (macOS), Explorer (Windows), pengelola berkas X11 yang ditargetkan (mis. Nautilus/Dolphin/Thunar; dicatat). Tujuan: sama. Folder dengan subfolder uji disiapkan (mis. `uji/a`, `uji/b`). |
| Sesi kedua | SSH/terminal lain ke kedua perangkat untuk `kill` bila tombol atau drag macet. |
| Git | Hash commit build dicatat. |

## Langkah 0: bangun dan luncurkan

Di tiap perangkat peserta, ikuti Langkah 0 runbook OS-nya (GF-MAC2, GF-WIN, GF-X11): bangun aplikasi desktop TANPA `dev-hooks` (build yang akan dirilis), luncurkan lewat jalur peluncuran OS itu, dan pastikan adaptor native terpilih (kemampuan `CONTROL_SOURCE`/`CONTROL_TARGET` terisi; bukan komponen nol atau tiruan; tidak ada `dev-hooks-active.json`). Tambahan khusus GF-DRAG:

1. Nyalakan `experimental.drag_native` di kedua perangkat (letak di UI Pengaturan: menunggu WS-53/WS-76; jangan mengarang nama lain).
2. Pastikan kemampuan drag native dilaporkan: `DRAG_SOURCE` pada perangkat asal dan `DRAG_TARGET` pada perangkat tujuan (`Hello.caps`; label dukungan di UI; penampil: menunggu WS-40/WS-53). Bila tidak dilaporkan, arah itu tidak punya adaptor drag: catat `belum dikerjakan` dan hentikan untuk arah tersebut.
3. Catat versi OS dan pengelola berkas kedua sisi.

## Langkah uji

Jalankan SELURUH blok untuk tiap arah di tabel "Arah". Tiap langkah diulang 10 percobaan; tiap percobaan dicatat berhasil/gagal.

- **GF-DRAG.1 Muatan drag diterima (langkah 1).** Di pengelola berkas sumber, pilih berkas (satu, beberapa, folder bertingkat, nama Unicode), tahan tombol kiri mouse fisik, seret ke tepi tata letak menuju tujuan. Hasil: daftar berkas muatan terbaca oleh Tetituts tanpa mengganggu drag di sumber; pindah fokus ke tujuan baru dilakukan melalui pengecualian drag berkas yang dikenali (bukan menunggu tombol dilepas); drag yang BUKAN berkas (teks, tautan) tidak memicu transfer berkas.
- **GF-DRAG.2 Drag native dimulai di tujuan (langkah 2).** Tombol fisik masih ditahan: kursor tujuan menunjukkan drag berkas (ikon/jejak drag OS) saat bergerak di layar tujuan; sumber drag di tujuan dimulai dari event sintetis dalam satu gesture berkelanjutan sampai dijatuhkan (kasus lintas mesin; inilah yang diuji spike WS-75 langkah 3 di satu Mac dan kini diuji lintas mesin).
- **GF-DRAG.3 Drop di subfolder pilihan.** Lepaskan tombol di atas subfolder `uji/a` di pengelola berkas tujuan lalu di `uji/b`. Hasil: berkas muncul PERSIS di subfolder itu (bukan di folder penerimaan Tetituts atau tempat lain); isinya identik (SHA-256 sumber = tujuan); nama dan struktur folder utuh; sumber tetap utuh (tidak berpindah/terhapus, tidak berubah); konflik nama ditangani oleh pengelola berkas tujuan (dicatat perilakunya).
- **GF-DRAG.4 Escape.** Tekan Escape di tengah perpindahan (sebelum dan sesudah melintasi tepi). Hasil: drag dibatalkan tanpa sisa: tidak ada berkas di tujuan (termasuk file promise/sementara), sumber utuh, tombol dan keadaan drag lepas di kedua sisi, kendali kembali normal.
- **GF-DRAG.5 Tombol dilepas di tengah.** Lepaskan tombol saat kursor masih di antara/di layar sumber atau di area non-drop: tidak ada transfer yang diterbitkan ke tempat salah; drag dibatalkan bersih.
- **GF-DRAG.6 Putus koneksi sebelum drop.** Putus jaringan (matikan Wi-Fi/cabut kabel) dan/atau bunuh proses salah satu sisi saat drag berlangsung: drag dibatalkan, tidak ada berkas parsial, tidak ada drag/tombol tersangkut, kendali pulih dan tombol dilepas dengan waktu terukur + 200 ms <= 2 detik menurut AP ([README.md](README.md), "Aturan ukur pelepasan"; acuan = saat jaringan diputus atau proses dibunuh); ulangi untuk pengendali dan tujuan.
- **GF-DRAG.7 Persetujuan dan ikatan.** (a) Cabut izin berbagi file saat drag: batal bersih. (b) Ganti tujuan di tengah drag atau mulai gesture kedua saat transfer drag pertama berjalan: transfer terikat ke satu tujuan dan satu gesture (gesture lain tidak membuat transfer ganda). (c) Peer tak dipercaya/dicabut: tidak ada drag. (d) Berkas besar (mis. 1 GiB): drop menyelesaikan transfer terverifikasi sebelum file promise/berkas dipenuhi; input tetap responsif.
- **GF-DRAG.8 Pemulihan input.** Setelah tiap skenario batal/gagal: tidak ada tuts/tombol tersangkut; pelepasan menurut AP (waktu terukur + 200 ms <= 2 detik); `experimental.drag_native` dimatikan lalu kembali ke perilaku tanpa drag (tahan = perpindahan menunggu dilepas) berjalan tanpa restart atau dicatat bila butuh restart.

## Arah

Asal/tujuan = OS pengendali/OS tujuan. ID Tabel B = `X-DRAG-<asal>-<tujuan>` dengan asal/tujuan dalam {macos, windows, linux}. Di matriks tiap arah punya Status kode dan Status gerbang (matriks, "Format kolom status"); awal: Status kode `belum dikerjakan` untuk SEMUA arah (belum ada kode drag native di arah mana pun; macOS hanya kerangka `platform/macos/src/drag.rs:17` "belum diimplementasikan"), Status gerbang `menunggu-gerbang`.

| Arah (ID) | Pengelola berkas sumber -> tujuan | Bergantung pada | Status kode awal |
|---|---|---|---|
| `X-DRAG-macos-macos` | Finder -> Finder | WS-75 (keputusan lanjut), WS-76 | `belum dikerjakan` (kerangka `drag.rs:17`) |
| `X-DRAG-macos-windows` | Finder -> Explorer | WS-79 / Q-9(a), WS-75 lanjut | `belum dikerjakan` |
| `X-DRAG-windows-macos` | Explorer -> Finder | WS-79 / Q-9(a), WS-75 lanjut | `belum dikerjakan` |
| `X-DRAG-macos-linux` | Finder -> pengelola berkas X11 | WS-79 / Q-9(a), WS-75 lanjut | `belum dikerjakan` |
| `X-DRAG-linux-macos` | pengelola berkas X11 -> Finder | WS-79 / Q-9(a), WS-75 lanjut | `belum dikerjakan` |
| `X-DRAG-windows-linux` | Explorer -> pengelola berkas X11 | WS-79 / Q-9(a) | `belum dikerjakan` |
| `X-DRAG-linux-windows` | pengelola berkas X11 -> Explorer | WS-79 / Q-9(a) | `belum dikerjakan` |
| `X-DRAG-windows-windows` | Explorer -> Explorer | tidak dijadwalkan plan | `belum dikerjakan` |
| `X-DRAG-linux-linux` | X11 -> X11 | tidak dijadwalkan plan | `belum dikerjakan` |

Wayland (GNOME/KDE) sebagai asal atau tujuan: di luar lingkup plan ("TIDAK termasuk" butir 8; tidak ada jalur yang didukung bagi aplikasi pihak ketiga). Tidak ada ID arah untuk Wayland; jalurnya zona drop (`GF-WL`, sel `linux_wayland/both/drop_zone/lan`). Arah sesama OS yang tidak dijadwalkan hanya dijalankan bila kodenya ada dan perangkatnya tersedia; tidak menjadi syarat rilis Q-10, tetapi TETAP termasuk himpunan arah OS-nya untuk aturan sel (lihat "Sel matriks yang ditutup"), jadi selama belum `lulus` arah itu menahan sel `drag_native` OS tersebut.

Urutan yang disarankan: `X-DRAG-macos-macos` dulu (paling dekat dengan kode yang ada); lalu minimal satu arah lintas OS untuk memenuhi Q-10(b). Bila WS-75 memutuskan berhenti dan Q-9 diperlakukan (b), tidak ada arah lintas OS yang punya kode: Q-10(b) tidak dapat dipenuhi sampai WS-79 menghasilkan kode untuk satu arah; ini keadaan yang dicatat, bukan kegagalan gerbang.

## Nilai yang dicatat

| Nilai | Satuan/format | Langkah |
|---|---|---|
| Hash commit; OS+versi dan pengelola berkas kedua sisi; arah (ID) | teks | 0 |
| `DRAG_SOURCE`/`DRAG_TARGET` yang dilaporkan | daftar | 0 |
| Percobaan langkah 1 berhasil dari 10 | bilangan/10 | 1 |
| Percobaan langkah 2-3 (drag native dimulai, drop di subfolder benar) berhasil dari 10 | bilangan/10 | 2, 3 |
| Berkas salah tempat, sumber berubah/terhapus, sisa parsial | bilangan (target 0) | 3, 4, 5, 6 |
| Escape: sisa di tujuan, drag tersangkut | bilangan (target 0) | 4 |
| Putus koneksi: sisa, tombol tersangkut, waktu pulih | bilangan, detik | 6 |
| Hash SHA-256 sumber vs tujuan | hex | 3, 7 |
| Perilaku konflik nama di pengelola berkas tujuan | teks | 3 |
| Batas OS/pengelola berkas yang ditemukan | teks | semua |

## Kriteria lulus

Per arah (ID), arah itu `lulus` hanya bila semuanya berikut terpenuhi:
- Langkah 0 terpenuhi (build tanpa kait, adaptor native terpilih, `DRAG_SOURCE`/`DRAG_TARGET` dilaporkan).
- GF-DRAG.1: muatan terbaca pada >= 9 dari 10 percobaan (ambang yang sama dengan spike WS-75; plan asal bagian 8 tidak menetapkan angka lain).
- GF-DRAG.2-3: drag native dimulai di tujuan dan berkas muncul di subfolder pilihan dengan hash identik pada >= 9 dari 10 percobaan; sumber utuh pada 10 dari 10.
- Nol berkas di tempat yang salah, nol sisa parsial, nol drag/tombol tersangkut pada seluruh percobaan GF-DRAG.3 sampai .8; Escape membatalkan tanpa sisa pada 10 dari 10; putus koneksi membatalkan bersih dan pelepasan menurut AP (terukur + 200 ms <= 2 detik).
- Transfer terikat ke satu tujuan, satu gesture, dan persetujuan yang masih berlaku (GF-DRAG.7).
- Arah yang tidak punya kode atau perangkat dicatat `belum dikerjakan`; arah yang terbukti tidak mungkin karena batas OS dicatat `gagal` dengan catatan "batas OS: …" beserta buktinya (di matriks: Status gerbang tetap `menunggu-gerbang`, batas ditulis di Bukti); keduanya bukan `lulus` dan keduanya menahan sel. Tes yang melewati dirinya dan spike satu Mac (WS-75, L-18) bukan bukti GF-DRAG.
- Syarat rilis Q-10(b): terpenuhi hanya bila SETIDAKNYA SATU arah dengan asal dan tujuan beda OS berstatus `lulus`.

## Sel matriks yang ditutup

Rujuk `docs/matriks-kemampuan.md`, Aturan 3e. Aturan sel (satu aturan, identik dengan matriks Aturan 3e): himpunan arah sebuah OS = SEMUA baris tabel "Arah" GF-DRAG yang memuat OS itu sebagai asal atau tujuan, termasuk arah yang `belum dikerjakan` dan arah yang tidak dijadwalkan plan (`macos`: 5 arah; `windows`: 5 arah; `linux`: 5 arah). Sel `<os>/both/drag_native/lan` naik hanya bila setiap arah dalam himpunan itu berstatus `lulus` di lembar hasil GF-DRAG ber-"Rute: lan" (dan GF-LAN lulus dengan OS itu peserta). Arah yang tidak `lulus` (termasuk `belum dikerjakan` atau `gagal` karena batas OS) ditulis di kolom Bukti sel dan menahan sel. `X-DRAG-*` dan lembar GF-DRAG biasa hanya menutup sel `…/drag_native/lan`; sel `…/drag_native/tailscale` dan `…/ble` hanya naik bila blok GF-DRAG diulang di rute itu dengan lembar hasil terpisah (Rute: tailscale/ble) dan aturan yang sama terpenuhi di rute itu. Sel `linux_wayland/both/drag_native/*` tidak dapat ditutup (plan TIDAK termasuk butir 8).

| Sel grid | Ditutup oleh |
|---|---|
| `macos/both/drag_native/lan` | 5 arah, semua harus `lulus`: `X-DRAG-macos-macos`, `X-DRAG-macos-windows`, `X-DRAG-windows-macos`, `X-DRAG-macos-linux`, `X-DRAG-linux-macos` |
| `windows/both/drag_native/lan` | 5 arah, semua harus `lulus`: `X-DRAG-windows-windows`, `X-DRAG-windows-macos`, `X-DRAG-macos-windows`, `X-DRAG-windows-linux`, `X-DRAG-linux-windows` |
| `linux/both/drag_native/lan` | 5 arah, semua harus `lulus`: `X-DRAG-linux-linux`, `X-DRAG-linux-macos`, `X-DRAG-macos-linux`, `X-DRAG-linux-windows`, `X-DRAG-windows-linux` |
| `linux_wayland/both/drag_native/*` | TIDAK dapat ditutup: plan TIDAK termasuk butir 8 |

Butir Tabel B: `X-DRAG-<asal>-<tujuan>` untuk tiap arah (lihat tabel "Arah"; Wayland tidak punya arah). Status `X-DRAG-*` dinilai dari lembar ber-"Rute: lan"; lembar di rute lain hanya dipakai untuk sel `…/drag_native/tailscale` dan `…/ble`.

## Bila gagal

Catat arah (ID), langkah dan nomor percobaan, OS+versi dan pengelola berkas kedua sisi, hash build, log aplikasi (tanpa nama berkas pribadi), rekaman layar, dan keadaan akhir (berkas di mana, sumber utuh atau tidak, tombol tersangkut atau tidak). Butir arah menjadi `gagal`; Status gerbang sel dan baris terkait tetap `menunggu-gerbang` dengan kolom Bukti berisi "GF gagal <tanggal>, lembar hasil"; tidak ada klaim parsial. Kegagalan yang merusak/menghapus berkas sumber atau meninggalkan tombol/tuts tersangkut adalah P1. Bila kegagalan berasal dari batas OS yang terbukti (mis. tidak ada jalur resmi), arah tetap `gagal` dengan catatan "batas OS: …" dan buktinya (tidak ada status "tidak didukung"); zona drop tetap menjadi jalur arah itu, dan dampaknya pada Q-10 dilaporkan ke pengguna (jika tidak ada satu pun arah lintas OS yang lulus, permintaan drag lintas layar belum dipenuhi).

## Lembar hasil

```
GF-DRAG hasil (satu blok per arah)
Tanggal:                 Penguji:
Commit (git rev-parse HEAD):
Arah (ID): X-DRAG-<asal>-<tujuan>
Perangkat asal: OS+versi / pengelola berkas / build:
Perangkat tujuan: OS+versi / pengelola berkas / build:
Rute: lan | tailscale | ble (satu lembar per rute; X-DRAG-* hanya dari lembar lan)   Jaringan:
Langkah 0:  tanpa dev-hooks [ ]  experimental.drag_native aktif kedua sisi [ ]  DRAG_SOURCE/DRAG_TARGET dilaporkan [ ]
Hasil per langkah (lulus | gagal | terblokir-manusia (H-n) | belum dikerjakan):
 .1 (__/10)  .2+.3 (__/10)  .4 (__/10)  .5  .6 (asal/tujuan)  .7(a-d)  .8
Berkas salah tempat / sisa parsial / sumber berubah / tersangkut: 
Hash SHA-256 sumber vs tujuan:
Bukti/log (jalur berkas, rekaman):
Butir Tabel B: X-DRAG-<asal>-<tujuan> = ___
Q-10(b): arah lintas OS yang lulus = ___ (ya/tidak)
Sel grid terkait = lulus-gerbang | menunggu-gerbang (lulus-gerbang hanya bila SEMUA arah himpunan OS itu lulus di rute ini dan gerbang rute lulus)
Waktu pelepasan .6/.8 per percobaan (AP; mentah / +200 ms):
Catatan/batas:
```
