# Catatan pengujian

[Audit](README.md) · [Rencana perbaikan](PLAN.md) · [Observasi WebKit](evidence/webview.json) · [Cuplikan keluaran engine](evidence/engine.txt)

Pengujian lokal pada 12 Desember 2026 menggunakan macOS arm64, Rust dan Cargo 1.99.1, Node 24.18.0, revisi `2792e672facb9b3ed42a3fc7ef333380f5e1a367`. Direktori hasil kompilasi terpisah dari aplikasi harian. Perintah di bawah merupakan padanan ringkas untuk mengulang pemeriksaan pada revisi yang sama.

## Tes bawaan

| Pemeriksaan | Hasil | Perintah dari akar repo |
|---|---|---|
| Rust inti, integrasi dan contoh | 1.121 lulus, 1 dilewati pada putaran standar | `rtk cargo test --locked --all-targets -- --test-threads=1` |
| Adapter macOS | 184 lulus, 3 dilewati | `rtk cargo test --locked --manifest-path platform/macos/Cargo.toml -- --test-threads=1` |
| Desktop Tauri | 135 lulus, 1 dilewati | `rtk cargo test --locked --manifest-path desktop/Cargo.toml -- --test-threads=1` |
| Panel dan navigasi Node | 432 lulus | `rtk node --test --test-concurrency=1 "desktop/ui-tests/*.test.mjs"` |
| Transfer 1 GiB terpisah | Lulus, ukuran dan SHA-256 cocok, area sementara bersih | `rtk cargo test --locked --test engine_sharing one_gib_transfer_hash_matches_source -- --ignored --exact --test-threads=1` |
| Uji mandiri aplikasi di WebView macOS | 27 aksi lulus, nol galat konsol | `rtk cargo run --locked --manifest-path desktop/Cargo.toml --features dev-hooks -- --self-test ui` |
| Aturan pengemasan dan rilis | 2 tes Ruby dan 4 tes Python lulus | `rtk ruby desktop/packaging/tests/test-push-policy.rb` dan `rtk python3 -B desktop/packaging/tests/test-release-gate.py` |
| Pengolah data latensi | 7 tes lulus dengan data uji | `rtk python3 -B -m unittest discover -s scripts/local -p test_lat.py` |

Jumlah tes Rust standar adalah **1.440 lulus dan 5 dilewati**. Sesudah [tes 1 GiB](../../tests/engine_sharing.rs#L1686) dijalankan sendiri dengan biner tes yang sama, **1.441 tes Rust unik lulus dan empat belum berjalan**. Keempatnya mencakup menyembunyikan kursor fisik, inspeksi monitor, inspeksi daya, dan serah terima installer QA bertanda tangan. Tes macOS mencakup regresi `stale_fn_flag_never_reaches_letters` pada revisi ini.

Transfer 1 GiB memakai dua endpoint lokal dan data buatan. Waktu 328,52 detik mencakup pembuatan data, transfer, hashing dan pembersihan dengan biner debug. Angka ini tidak mengukur kecepatan LAN atau respons keyboard. Uji mandiri desktop memakai build `dev-hooks` dari salinan sementara revisi yang sama dan IPC simulasi. Tidak ada instalasi paket.

## Format dan lint

Format Rust lulus untuk ketiga manifest. Untuk mengulang, jalankan `rtk cargo fmt --check` dan `rtk cargo clippy --locked --all-targets -- -D warnings` dari akar crate masing-masing.

| Crate | Clippy ketat | Tindak lanjut |
|---|---|---|
| Inti | Gagal pada satu lint `cloned_ref_to_slice_refs` dalam kode tes | [xfer.rs baris 4121](../../src/engine/sharing/xfer.rs#L4121) membentuk `[batch.clone()]`. Bandingkan hasil sebagai slice dengan `std::slice::from_ref(&batch)`, kemudian jalankan kembali tes dan lint. |
| Desktop | Lulus | Konfigurasi fitur standar di macOS. |
| Platform macOS | Lulus untuk crate adapter, dependensi inti mengeluarkan 9 peringatan kode tidak terpakai | [Manifest](../../platform/macos/Cargo.toml#L23) membangun inti tanpa fitur bawaan. Tinjau penggunaan fitur di `clip_sync`, `router` dan `routes` sebelum menghapus kode. |

## Cara mereproduksi temuan

**UI.** Pengamatan visual menggunakan WKWebView macOS terpisah dengan penyimpanan nonpersisten. Pemuat uji memasang [IPC tiruan](../../desktop/ui/lib/ipc.js) dari [fixture repo](../../fixtures/ipc/app_state.json) sebelum memuat modul aplikasi. Skrip mengubah nama lokal ke *Studio Mac*, mengatur fokus lokal, lalu mengubah keadaan sesuai skenario. CSS dan logika panel berasal dari revisi audit. [Data observasi](evidence/webview.json) berisi nilai yang ditampilkan, argumen IPC terpilih, fokus dan ukuran. Data tidak berasal dari komputer lawan nyata.

| ID | Kondisi dan tindakan yang membedakan kasus |
|---|---|
| 02 | Pancarkan `pairing_prompt` untuk penerima. Terima dengan izin kontrol aktif, tahan hasil akhir, kemudian klik kotak kontrol. Bandingkan centang dengan daftar panggilan konfirmasi. |
| 03 | Gandakan perangkat online yang mengizinkan file serta clipboard. Beri ID berbeda, pertahankan nama dan folder. Baca label tombol yang terlihat dan `aria-label` keduanya. |
| 05 | Buat satu konflik penerimaan `report.pdf`. Ketik nama pertama, pilih Rename, edit lagi, lalu Apply choices. Bandingkan input, ringkasan dan `actions` pada `transfer_resolve`. |
| 11–13 | Beri layout satu monitor lokal, metadata revisi dan nol peer. Periksa pesan. Klik kedua pintasan dari Devices dan Files dengan izin kirim lokal dimatikan. Ukur fokus dan atribut `open`. Ubah BLE menjadi `not-in-build` dengan izin Bluetooth ditolak pada macOS. |
| 14 | Jalankan tujuh panel pada 1140 × 800 terang, 520 × 560 gelap dan 520 × 560 terang dengan zoom 200%. Tambahkan satu tawaran dengan sisa 59 detik. Ukur posisi tombol terhadap area pandang sebelum menggulir. Pengukuran ini memakai navigasi Files biasa, bukan klik notifikasi sistem. |

**Engine.** Eksperimen berikut memakai salinan sumber sementara dengan tambahan tes diagnostik. [Keluaran terpilih](evidence/engine.txt) mencatat apa yang terjadi saat kode berjalan. Selesainya eksperimen berarti perilaku berhasil diamati. Hasil yang diinginkan setelah perbaikan ada di [rencana](PLAN.md). Eksperimen ini tidak termasuk dalam jumlah tes standar.

| ID | Titik awal di repo | Kondisi uji dan pembanding |
|---|---|---|
| 01 | [Tes tujuan terkunci](../../tests/engine_control.rs#L387) | Dua engine loopback dengan sumber dan tujuan input tiruan. Periksa bahwa permintaan pertama ditolak saat terkunci. Simulasikan tidur dan bangun tanpa membuka kunci. Minta kendali lagi dan baca status tujuan. Bandingkan dengan [tes shared pointer](../../tests/engine_shared.rs#L765). |
| 04, 06 | [Manajer](../../src/transfer_mgr.rs#L4601) dan [penyimpanan](../../src/transfer_storage.rs#L2436) | Buat dua file uji masing-masing satu byte dan hash yang cocok. Teruskan aksi hasil manajer ke `Receiver::publish_entries` nyata. Ulangi dengan dua konflik dan satu nama tidak sah, kemudian hanya satu konflik dan pembatalan. Baca file hasil dan periksa konten lama. |
| 07 | [Clipboard tiruan](../../src/engine/sharing/clip.rs#L1095) | Kembalikan `Backpressure` hanya untuk penawaran teks. Pertahankan koneksi dan isi clipboard, panggil pemeriksaan waktu pada detik 1, 30, 300 dan 3.600. |
| 08 | [Broadcast loopback](../../tests/engine_broadcast.rs#L72) | Periksa kesiapan sebelum memulai. Kunci satu-satunya tujuan simulasi dan mulai Broadcast. Baca fokus, status tujuan dan hasil `AcquireLifecycle` setelah 1, 2 dan 3 detik. |
| 10 | [Pengendali tiruan](../../src/engine/control.rs#L3553) | Lakukan dua siklus kendali biasa dan kembali lokal. Tolak pelepasan hanya di siklus pertama, kemudian izinkan. Periksa mode adapter dan keputusan pengendali pada setiap siklus. Bandingkan dengan dua siklus sukses tanpa gangguan. |

**Batas bukti.** Temuan 09 menghubungkan dua tes yang menguji bagian berbeda. Instalasi pembaruan tidak dijalankan. Pada 11, jalur antrean transfer dinilai dari tes dan kode. Pengujian ini tidak memeriksa akun GitHub, status CI jarak jauh, penandatanganan produksi, adapter Windows/Linux secara native, izin di komputer sehari-hari, input lintas mesin, VoiceOver atau Narrator.

## Cakupan dukungan

[Matriks](../../desktop/support-matrix.json) memuat empat target OS atau backend, delapan kombinasi peran dan fitur, serta tiga rute. Status implementasi terdiri dari 27 `app-compiled`, 56 `adapter-compiled`, 1 `verified-locally` dan 12 `not-implemented`. Seluruh 96 status validasi fisik masih `pending-validation`. Shared pointer memiliki [prosedur tersendiri](../gerbang/GF-POINTER.md). Bukti audit ini tidak mengubah matriks.
