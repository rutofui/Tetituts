# Probe sumber Explorer untuk pilot Explorer → Finder

**Status** — example tersedia dan pembacaan fisik belum diuji. Explorer bertindak sebagai sumber OLE. Jendela probe di PC yang sama bertindak sebagai `IDropTarget`. Tujuan Finder diuji terpisah pada Mac.

## Apa yang diukur

Thread utama memanggil `OleInitialize`, memasang jendela di tengah tepi kanan area kerja monitor utama, mendaftarkannya dengan `RegisterDragDrop`, dan memompa pesan semua jendela pada STA. Saat konfigurasi layar berubah, probe menghitung ulang posisi tepi. Jendela terlihat dan mengambil ruang klik selama probe berjalan. Tutup dengan X untuk mencabut registrasi dan mengakhiri STA. [RegisterDragDrop](https://learn.microsoft.com/en-us/windows/win32/api/ole2/nf-ole2-registerdragdrop)

Saat `DragEnter`, probe memeriksa `MK_LBUTTON` dan keadaan tombol saat itu, meminta `CF_HDROP` dari `IDataObject::GetData`, membaca nama dengan `DragQueryFileW`, lalu melepas medium dengan `ReleaseStgMedium`. Probe mengambil sampel tombol lagi setelah pembacaan. Log memuat ID thread, koordinat, mask efek, daftar path, dan waktu sejak callback masuk. Daftar dibatasi pada 10.000 path pilihan teratas dan empat juta unit UTF-16. Folder tampil sebagai satu path. [IDropTarget::DragEnter](https://learn.microsoft.com/en-us/windows/win32/api/oleidl/nf-oleidl-idroptarget-dragenter)

| Mode | Saat hover | Akhir gesture di area probe |
|---|---|---|
| `copy` | Menawarkan COPY hanya bila diizinkan Explorer dan daftar terbaca saat tombol ditahan | Operator melepas klik. Callback Drop mengembalikan NONE. |
| `cancel` | Selalu NONE | Operator menekan Escape sambil tetap menahan klik. Catat berakhirnya drag di Explorer serta DragLeave. |

Kedua mode hanya membaca nama. Probe tidak membuka isi, memilih folder tujuan, menulis berkas, menyuntikkan input, atau meminta Explorer menghapus sumber. Bila kursor keluar dari probe, target di bawah kursor mengendalikan drop berikutnya.

## Build dari Mac

Gunakan target Rust `x86_64-pc-windows-gnu` dan, untuk link, toolchain host MinGW-w64 x86-64 dengan `x86_64-w64-mingw32-dlltool` dan linker GCC. Dari root checkout:

```sh
rtk proxy /Users/ahmadluthfi/.codex/skills/orchestrator/scripts/jalankan-aman.sh --label WS-5/explorer -- rtk proxy cargo check -j 1 --locked --manifest-path platform/windows/Cargo.toml --target x86_64-pc-windows-gnu --example drag_probe
rtk proxy /Users/ahmadluthfi/.codex/skills/orchestrator/scripts/jalankan-aman.sh --label WS-5/explorer -- rtk proxy cargo build -j 1 --locked --manifest-path platform/windows/Cargo.toml --target x86_64-pc-windows-gnu --example drag_probe
```

Dengan direktori target bawaan, hasil build ada di `platform/windows/target/x86_64-pc-windows-gnu/debug/examples/drag_probe.exe`. Catat SHA-256 saat menyerahkan biner. Build pada Mac run ini berhenti sebelum link karena `dlltool` tidak tersedia.

## Sesi operator HYPE-R

Sesi fisik menunggu biner dan persetujuan untuk menjalankan probe. Build dan tes otomatis di HYPE-R tetap tertahan karena pengaman Windows belum tersedia.

1. Pakai desktop interaktif Windows 11, mouse fisik dengan tombol utama di kiri, Explorer serta probe pada tingkat izin pengguna biasa. Catat build Windows, SHA-256 biner dan susunan layar. Siapkan folder uji berisi berkas lokal, pilihan multi-berkas dan folder Unicode. Catat path dan hash berkas awal. Nama lengkap akan tercetak di log.
2. Dari PowerShell di folder biner, jalankan `.\drag_probe.exe copy | Tee-Object copy.log`. Seret pilihan dari Explorer ke bagian kosong di bawah judul jendela probe. Tahan klik dan berhenti bergerak. Cocokkan seluruh daftar path dengan pilihan ketika tombol **masih ditahan**. Pastikan ID thread DragEnter sama dengan STA, `held_before=true`, `held_after=true`, dan `hover_effect=1`. Baru lepaskan di bagian kosong dan catat `Drop … effect=NONE`.
3. Tutup probe. Jalankan `.\drag_probe.exe cancel | Tee-Object cancel.log`. Ulangi hover, cocokkan path dan `hover_effect=0`, lalu tekan Escape sebelum melepas klik. Catat `DragLeave`, hilangnya ghost drag saat tombol masih ditahan, dan apakah klik/drag berikutnya normal. DragLeave juga bisa terjadi saat kursor keluar, sehingga pengamatan operator diperlukan.
4. Ulangi sepuluh kali per mode. Catat hasil tiap percobaan, kesesuaian nama dan jumlah, waktu callback, sumber utuh serta salinan/sisa tak terduga. Cocokkan hash awal dan akhir. Ambang baca ≥9/10, sumber utuh 10/10, Escape bersih 10/10, nol sisa dan tombol macet. Pembacaan setelah release cepat dicatat gagal jika sampel tombol kedua sudah lepas.

Probe ini mengukur komponen sumber lokal. Penghentian drag oleh adaptor tanpa Escape fisik, kontinuitas saat capture beralih, tepi produk saat idle, dan dispatcher Tauri masih memerlukan pengujian integrasi. Arah Finder → Explorer juga masih terbuka. Untuk membuktikan Explorer sebagai tujuan, helper harus menjalankan `DoDragDrop`, menyediakan `FileGroupDescriptorW` dan `FileContents` per indeks melalui `IStream`, lalu membuktikan verifikasi byte, pilihan subfolder, dan pembersihan saat stream dibatalkan. Belum ada hasil fisik untuk kedua arah.
