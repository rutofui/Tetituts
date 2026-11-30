# GF-KEY: keyboard lintas layout, IME, dead key, AltGr, tukar Ctrl/Cmd

Status gerbang: belum dijalankan (tidak ada perangkat). Jangan ubah status sel matriks dari bukti lokal.

## Tujuan

Mencatat dan memverifikasi perilaku keyboard saat layout pengendali berbeda dari layout tujuan. Semantik yang diuji (plan, "TIDAK termasuk" butir 10 dan plan asal bagian 5): pengendali mengirim POSISI TUTS FISIK (HID usage) beserta status tekan/lepas, bukan karakter; KARAKTER yang muncul mengikuti layout keyboard yang aktif di TUJUAN; opsi tukar Ctrl/Cmd per tujuan. IME, dead key, dan AltGr tidak dikerjakan secara khusus oleh plan ini; gerbang ini menguji batasnya dan mencatatnya. Tiap kasus dinilai dengan taksonomi butir gerbang: `lulus` bila sesuai semantik di atas; `gagal` bila tidak, dengan catatan jenis: "batas: …" (perilaku terbatas tanpa kerusakan keadaan, mis. IME tidak menyusun) atau "menyimpang: …" (karakter mengikuti layout pengendali, tuts hilang/ganda, modifier/tuts tersangkut, komposisi merusak tujuan lain; ini cacat dan P1 bila tuts tersangkut). Batas tercatat TIDAK PERNAH menaikkan baris matriks (matriks, Aturan 4): baris `X-KEY-*` naik hanya bila semua kasusnya `lulus`.

## Perangkat dan prasyarat

| Butir | Syarat |
|---|---|
| Perangkat | Pasangan OS dengan layout berbeda. Minimal tiga pasangan berarah, tiap pasangan dengan layout pengendali berbeda dari tujuan: (1) macOS <-> Windows, (2) macOS <-> Linux (X11 dan, bila tersedia, Wayland), (3) Windows <-> Linux. Pasangan sesama OS dengan layout berbeda (mis. Mac US ke Mac DE) boleh ditambahkan. Dua perangkat pada satu LAN per pasangan; perangkat yang sama boleh dipakai di beberapa pasangan. |
| Layout uji | Minimal: US QWERTY, DE QWERTZ (AltGr, `@` `€` `\|`, dead key), FR AZERTY, satu layout dengan dead key (US-International atau DE `´` `^` `` ` ``). Untuk IME: Jepang (Hiragana/Kana) atau Mandarin pinyin atau Korea pada tujuan; IME pada tiap OS yang diuji dicatat. Layout dan IME aktif di tiap perangkat dicatat sebelum tiap langkah. |
| Prasyarat gerbang | Kendali dasar di OS bersangkutan berfungsi (GF-MAC2, GF-WIN, GF-X11, atau GF-WL untuk OS itu sudah dijalankan pada versi build yang sama, atau paling tidak GF-XXX.2 dari runbook itu lulus pada build ini). Tanpa itu, kegagalan di sini tidak dapat dibedakan dari kegagalan kendali dasar. |
| Alat | Editor teks sederhana di tujuan dan kolom kata sandi/Tampilan tuts mentah (mis. penampil kode tuts: `xev` di X11, "Keyboard Viewer" macOS, `showkey`/penampil input Windows yang dicatat); sesi kedua untuk menghentikan proses bila tuts tersangkut (R-2). |
| Build | Build biasa TANPA `dev-hooks` di tiap perangkat; Langkah 0 runbook OS terkait. |

## Langkah 0: bangun dan luncurkan

Di TIAP perangkat peserta, jalankan Langkah 0 runbook OS-nya (GF-MAC2 Langkah 0, GF-WIN Langkah 0, GF-X11 Langkah 0, atau GF-WL Langkah 0 untuk compositor yang dipakai): bangun aplikasi desktop tanpa `dev-hooks`, luncurkan lewat jalur peluncuran OS itu, dan pastikan adaptor native terpilih (kemampuan `CONTROL_SOURCE`/`CONTROL_TARGET` terisi; bukan komponen nol, bukan tiruan; tidak ada `dev-hooks-active.json`). Penampil kemampuan di UI: menunggu WS-40/WS-53. Tambahan khusus GF-KEY: catat layout dan IME aktif tiap perangkat dengan perintah OS (macOS: Pengaturan Sistem > Keyboard > Sumber Masukan; Windows: Pengaturan > Waktu & Bahasa > Bahasa & wilayah; X11: `setxkbmap -query`; Wayland: pengaturan desktop, catat tampilan sumber masukan).

## Langkah uji

Untuk tiap pasangan berarah (pengendali -> tujuan), ulangi blok. Catat layout pengendali (Lp) dan layout tujuan (Lt) tiap kali.

- **GF-KEY.1 Karakter mengikuti layout tujuan (X-KEY-LAYOUT).** Lp = US, Lt = DE: tekan tuts fisik berlabel Y (US) dan Z (US) di pengendali; di tujuan tampil `z` dan `y` (posisi fisik, bukan label pengendali). Ulangi untuk baris angka/simbol (`-`, `=`, `[`, `]`, `;`, `'`, `\`, `/`), tuts ekstra ISO (`<` `>` `|`), dengan Shift. Lakukan juga Lp = DE, Lt = US; Lp = FR, Lt = US/DE; Lp = US, Lt = FR. Hasil: karakter yang muncul = karakter yang dihasilkan tuts di posisi itu pada layout tujuan; tidak ada karakter yang mengikuti layout pengendali; ketik 200 karakter acak dan bandingkan dengan keluaran yang diharapkan dari tabel posisi tuts (dibuat penguji sebelumnya).
- **GF-KEY.2 Layout sama sebagai kontrol.** Lp = Lt = US (atau sama pada kedua sisi): karakter identik. Hasil: jadi pembanding bahwa penyimpangan di langkah lain berasal dari layout.
- **GF-KEY.3 Pintasan (Ctrl/Cmd, Alt) pada layout berbeda.** Pintasan umum (salin, tempel, potong, urung, pilih semua, cari, simpan) memakai posisi fisik: pada Lt yang menempatkan huruf berbeda, catat apakah pintasan memicu aksi berdasarkan huruf layout tujuan (perilaku OS tujuan) dan bukan huruf di pengendali. Hasil: perilaku dicatat; tidak ada modifier tersangkut.
- **GF-KEY.4 Tukar Ctrl/Cmd per tujuan (X-KEY-CTRLCMD).** Pengendali Mac, tujuan Windows/Linux, lalu pengendali Windows/Linux dengan tujuan Mac. Tanpa tukar: Cmd+C dari Mac tiba sebagai Win/Super+C di tujuan; dengan tukar nyala untuk tujuan itu (HID Ctrl <-> GUI/Cmd, kiri dan kanan), Cmd+C/V/X/A/Z/F/S di Mac memicu Ctrl+C/V/X/A/Z/F/S di tujuan; Ctrl asli dari Mac tiba sebagai Win/Super. Hasil: tukar berlaku per tujuan (dua tujuan dengan pengaturan berbeda tidak saling memengaruhi); mematikan tukar kembali ke perilaku semula tanpa restart; tidak ada modifier tersangkut saat tukar diubah di tengah kendali (dicatat; batas boleh ditulis jika tukar hanya berlaku pada sesi/lease berikutnya).
- **GF-KEY.5 AltGr (X-KEY-ALTGR).** Lt = DE (atau PL, atau layout dengan AltGr lain): tekan tuts Alt KANAN (HID RightAlt) di pengendali + `Q`, `E`, `7`, `8`, `9`, `0`, `<`/`>`/`|`: tujuan menghasilkan `@`, `€`, `{`, `[`, `]`, `}`, `|` sesuai layout. Per OS tujuan: Windows memperlakukan AltGr sebagai Ctrl+Alt kiri sintetis (pastikan tidak ada Ctrl tersangkut dan tidak memicu pintasan); macOS memakai Option kanan; X11/Wayland memakai ISO_Level3_Shift (xkb). Pengendali Mac (Option kanan) ke tujuan Windows DE, dan pengendali Windows DE (AltGr) ke tujuan Mac. Hasil: karakter benar atau batas tercatat (mis. AltGr dari pengendali Windows tiba sebagai Ctrl+Alt di tujuan dan tidak menghasilkan karakter); tidak ada Ctrl/Alt tersangkut setelah dilepas.
- **GF-KEY.6 Dead key (X-KEY-DEADKEY).** Lt dengan dead key (DE `´` lalu `e`, `^` lalu `a`, `` ` `` lalu `o`; US-International `'` lalu `e`, `~` lalu `n`): ketik urutan dead key + huruf di pengendali; tujuan menghasilkan `é`, `â`, `ò`, `ñ`. Juga dead key lalu spasi (menghasilkan simbol berdiri sendiri), dead key ganda, dan dead key lalu tuts non-huruf. Uji dengan melintasi tepi di tengah urutan (dead key ditekan, lalu fokus berpindah): catat perilaku (urutan putus, dead key bocor ke tujuan lain?). Hasil: urutan lengkap pada satu tujuan menghasilkan karakter benar; urutan yang terputus tidak meninggalkan keadaan dead key yang merusak tujuan lain, atau batas dicatat.
- **GF-KEY.7 IME (X-KEY-IME).** Aktifkan IME di TUJUAN (mis. Hiragana atau pinyin); ketik dari pengendali tuts fisik yang menyusun komposisi (`n`,`i`,`h`,`o`,`n`,`g`,`o`), tekan konversi dan konfirmasi (Spasi, Enter), batalkan dengan Escape. Pindah IME on/off memakai pintasan milik tujuan (Ctrl+Spasi/Cmd+Spasi/Win+Spasi/Caps Lock/tuts Eisu-Kana, dicatat per OS) dikirim dari pengendali. Hasil: komposisi dan konversi bekerja di tujuan (jendela kandidat di tujuan), atau batas tercatat (mis. komposisi pecah saat fokus berpindah, tuts IME khusus tidak terpetakan). Catat bahwa IME pengendali tidak aktif selama kendali (tuts disuplai sebagai posisi fisik) dan bahwa tuts yang tak terpetakan dilaporkan sebagai hitungan.
- **GF-KEY.8 Caps Lock, Num Lock, tuts khusus.** Caps Lock di pengendali vs keadaan lock di tujuan; numpad dengan Num Lock; tuts media/fungsi/Fn; tuts Super/Win/Cmd; PrintScreen: catat tiap hasil. Tuts yang tak terpetakan ke OS tujuan dilaporkan (daftar HID belum dipetakan), tidak crash.
- **GF-KEY.9 Modifier tersangkut.** Setelah tiap langkah di atas, pastikan tidak ada modifier/tuts tersangkut di tujuan atau pengendali (ketik di editor; periksa penampil tuts mentah). Ulangi dengan memutus koneksi di tengah kombinasi modifier + dead key/AltGr: semua dilepas dengan waktu terukur + 200 ms <= 2 detik menurut AP ([README.md](README.md), "Aturan ukur pelepasan"; acuan = saat koneksi diputus; penampil input mentah di tujuan).

## Nilai yang dicatat

| Nilai | Satuan/format | Langkah |
|---|---|---|
| Pasangan (pengendali OS/versi -> tujuan OS/versi) dan layout/IME aktif tiap sisi | teks | semua |
| Tabel posisi tuts -> karakter yang diharapkan vs diterima (per layout tujuan) | tabel | 1, 2 |
| Karakter menyimpang dari yang diharapkan | daftar + bilangan | 1 |
| Hasil pintasan pada Lt berbeda | teks | 3 |
| Hasil tukar Ctrl/Cmd: pemetaan yang diterima, per tujuan | tabel | 4 |
| Hasil AltGr per OS tujuan: karakter, modifier sintetis | tabel | 5 |
| Hasil dead key: urutan, hasil, perilaku saat terputus | tabel | 6 |
| Hasil IME: IME, komposisi/konversi, pintasan on/off, batas | tabel | 7 |
| Tuts tak terpetakan (HID) dan perilaku lock/numpad | daftar | 8 |
| Modifier/tuts tersangkut, waktu pelepasan | bilangan, detik | 9 |
| Batas yang didukung (ringkas, per pasangan) | teks | semua |

## Kriteria lulus

Per pasangan berarah yang diuji, untuk butir terkait:
- GF-KEY.1/.2 (X-KEY-LAYOUT): karakter mengikuti layout tujuan pada seluruh kasus uji (200 karakter acak per kombinasi layout: 0 menyimpang dari tabel posisi tuts); nol karakter yang mengikuti layout pengendali; kontrol .2 identik.
- GF-KEY.4 (X-KEY-CTRLCMD): tukar per tujuan sesuai pemetaan di atas pada 7/7 pintasan, dapat dinyalakan/dimatikan tanpa restart; dua tujuan dengan pengaturan berbeda tidak saling memengaruhi; 0 modifier tersangkut.
- GF-KEY.5/6/7 (X-KEY-ALTGR, X-KEY-DEADKEY, X-KEY-IME): baris naik hanya bila SEMUA kasus `lulus` (karakter/komposisi benar sesuai layout dan IME tujuan). Kasus `gagal` dengan catatan "batas" ditulis di kolom Bukti baris itu (deskripsi, OS tujuan, layout/IME) dan baris tetap `menunggu-gerbang`. Satu pun kasus "menyimpang" adalah cacat yang harus diperbaiki (tiket), bukan batas.
- GF-KEY.3/.8: perilaku tiap kasus dicatat; 0 modifier tersangkut; tuts tak terpetakan dilaporkan sebagai hitungan, 0 crash.
- GF-KEY.9: nol modifier/tuts tersangkut; pelepasan saat koneksi diputus dengan waktu terukur + 200 ms <= 2 detik menurut AP.
- Daftar batas tersusun dan lengkap untuk pasangan itu dan ditulis di kolom Bukti baris `X-KEY-*` terkait di `docs/matriks-kemampuan.md`, bukan disembunyikan; batas tidak dihitung sebagai dukungan.
- Tes yang melewati dirinya (tes pemetaan `keymap` murni) bukan bukti gerbang. Pasangan atau butir yang tidak dapat dijalankan dicatat `belum dikerjakan` dan butir Tabel B terkait tidak ditutup.

## Sel matriks yang ditutup

Tidak ada sel grid yang ditutup langsung oleh gerbang ini (sel grid `os/role/feature/route` ditutup oleh gerbang OS dan gerbang rute). Butir Tabel B yang ditutup, bila kriteria di atas terpenuhi untuk pasangan yang dicakup: `X-KEY-LAYOUT` (GF-KEY.1, .2), `X-KEY-IME` (GF-KEY.7), `X-KEY-DEADKEY` (GF-KEY.6), `X-KEY-ALTGR` (GF-KEY.5), `X-KEY-CTRLCMD` (GF-KEY.4). Hasil dan batas dicatat di kolom Bukti Tabel B `docs/matriks-kemampuan.md`. Baris naik (`lulus-gerbang GF-KEY <tanggal>`) hanya bila semua kasusnya `lulus` pada ketiga pasangan wajib (lihat "Perangkat dan prasyarat"); Bukti menyebut pasangan yang diuji. Pasangan yang tidak diuji tidak diklaim.

## Bila gagal

Catat pasangan, OS+versi, layout/IME aktif kedua sisi, urutan tuts persis (posisi fisik), karakter yang diharapkan dan diterima, rekaman layar atau keluaran penampil tuts mentah, dan apakah ada modifier tersangkut. Butir di lembar hasil menjadi `gagal`; baris Tabel B terkait tetap `menunggu-gerbang` dengan Bukti "GF-KEY gagal <tanggal>, lembar hasil" (matriks, Aturan 5); tidak ada klaim parsial. Kegagalan P1 (tuts/modifier tersangkut, input bocor) menjadi tiket prioritas tertinggi ke pemilik adaptor (WS-20/WS-70/WS-71/WS-72) atau router (WS-13, tukar Ctrl/Cmd); keterbatasan yang bukan kerusakan dicatat `gagal` dengan catatan "batas" (bukan P1) dan ditulis di Bukti; baris tidak naik.

## Lembar hasil

```
GF-KEY hasil
Tanggal:                 Penguji:
Commit (git rev-parse HEAD):
Pasangan yang diuji (pengendali OS/versi/layout/IME -> tujuan OS/versi/layout/IME), satu baris tiap pasangan:
 1.
 2.
 3.
Langkah 0 per perangkat: build tanpa dev-hooks [ ]  adaptor native terpilih [ ]  layout/IME tercatat [ ]
Hasil per langkah per pasangan (lulus | gagal + catatan "batas: …" atau "menyimpang: …" | terblokir-manusia (H-n) | belum dikerjakan):
 .1  .2  .3  .4  .5  .6  .7  .8  .9
Tabel posisi tuts -> karakter, AltGr, dead key, IME, tukar Ctrl/Cmd (lampirkan):
Batas yang didukung (ringkas):
Bukti/log (jalur berkas, rekaman):
Waktu pelepasan .9 per percobaan (AP; mentah / +200 ms):
Butir Tabel B (lulus-gerbang | menunggu-gerbang + batas di Bukti): X-KEY-LAYOUT = ___  X-KEY-IME = ___  X-KEY-DEADKEY = ___  X-KEY-ALTGR = ___  X-KEY-CTRLCMD = ___
Catatan:
```
