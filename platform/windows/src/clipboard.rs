//! Clipboard Windows (teks Unicode, daftar berkas, penanda rahasia/asal). Diisi WS-70/S4.
//!
//! KONSTRUKTOR BEKU: `clipboard::System::new(opts: &AdapterOpts) -> io::Result<System>` (impl `ClipboardBackend`). Tanpa `named`.
//! Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Rancangan (kecocokan-port.md 3.2, kolom win):
//! - Token = `GetClipboardSequenceNumber()` (tanpa membuka clipboard; naik juga pada tulisan sendiri).
//!   Tidak ada utas pendengar `AddClipboardFormatListener`: trait K-3 tidak punya kanal pemberitahuan,
//!   engine memoll `change_token()`; pendengar hanya akan mempercepat (kolom win).
//! - `peek()` tanpa `OpenClipboard` (hanya `IsClipboardFormatAvailable`), kecuali dua penanda DWORD
//!   (`CanIncludeInClipboardHistory`/`CanUploadToCloudClipboard`) yang nilainya harus dibaca; bila
//!   clipboard tak bisa dibuka, penanda itu dianggap rahasia (konservatif: tidak diumumkan).
//! - `Files` (`CF_HDROP`) didahulukan atas `Text` (`CF_UNICODETEXT`). `DROPFILES` diurai/dibentuk sendiri
//!   (murni, bertes di host), tanpa `DragQueryFile`; hanya `fWide` yang didukung (ANSI diabaikan).
//! - Teks: UTF-16 <-> UTF-8; clipboard Windows memakai CRLF, nilai K-3 memakai LF (CRLF->LF saat baca,
//!   LF->CRLF saat tulis).
//! - Rahasia: format `ExcludeClipboardContentFromMonitorProcessing` (ada), atau
//!   `CanIncludeInClipboardHistory`/`CanUploadToCloudClipboard` bernilai DWORD 0. Trait tidak memuat
//!   argumen "rahasia" pada `write_*`, jadi penanda rahasia tidak pernah ditulis.
//! - Asal: format terdaftar `Tetituts.Origin` (nilai = nama profil, UTF-8 + NUL, hanya diagnosis);
//!   `ours` = format ADA, apa pun profilnya (pola macOS).
//! - `write_*`: atomik. `OpenClipboard(jendela pemilik)` memberi akses eksklusif; di dalamnya
//!   `GetClipboardSequenceNumber() != expect` -> `Changed`; lalu `EmptyClipboard` + `SetClipboardData`
//!   (render segera). Token baru = nomor urut dibaca sebelum `CloseClipboard`. Pemilik = jendela
//!   STATIC message-only dibuat per tulisan di utas pemanggil (`SetClipboardData` gagal bila pemilik NULL).
//! - Clipboard sibuk (`OpenClipboard` gagal setelah beberapa percobaan singkat) -> `WouldBlock` (U-3(c)).
//! - `clear_if_token`: dalam `OpenClipboard`, hanya bila nomor urut == token DAN penanda asal ada.

#![cfg_attr(not(windows), allow(dead_code))]

/// Logika murni (tanpa FFI); dites di host.
pub(crate) mod logic {
    pub const FORMAT_ORIGIN: &str = "Tetituts.Origin";
    pub const FORMAT_EXCLUDE: &str = "ExcludeClipboardContentFromMonitorProcessing";
    pub const FORMAT_HISTORY: &str = "CanIncludeInClipboardHistory";
    pub const FORMAT_CLOUD: &str = "CanUploadToCloudClipboard";

    /// Ukuran `DROPFILES` (pFiles u32, pt 2xi32, fNC u32, fWide u32).
    pub const DROPFILES_HEADER: usize = 20;

    /// Format yang tersedia di clipboard (hasil `IsClipboardFormatAvailable`).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Avail {
        pub text: bool,
        pub hdrop: bool,
        pub exclude: bool,
        pub history: bool,
        pub cloud: bool,
        pub origin: bool,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Kind {
        Text,
        Files,
    }

    /// Jenis (berkas didahulukan), dan `ours`.
    pub fn kind_of(a: &Avail) -> Option<Kind> {
        if a.hdrop {
            Some(Kind::Files)
        } else if a.text {
            Some(Kind::Text)
        } else {
            None
        }
    }

    /// Nilai DWORD penanda riwayat/awan: 0 = jangan sertakan = rahasia. Bukan DWORD utuh = bukan rahasia.
    pub fn flag_is_secret(bytes: &[u8]) -> bool {
        bytes.len() >= 4 && u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) == 0
    }

    /// Rahasia dari format yang ada. `read_flag(history)` dipanggil hanya bila format itu ada; hasil
    /// `None` (tak terbaca) = rahasia.
    pub fn sensitive(a: &Avail, mut read_flag: impl FnMut(bool) -> Option<Vec<u8>>) -> bool {
        if a.exclude {
            return true;
        }
        (a.history && read_flag(true).is_none_or(|b| flag_is_secret(&b)))
            || (a.cloud && read_flag(false).is_none_or(|b| flag_is_secret(&b)))
    }

    /// Isi format asal: nama profil (kosong -> "default") + NUL.
    pub fn origin_payload(profile: &str) -> Vec<u8> {
        let mut v = if profile.is_empty() {
            "default"
        } else {
            profile
        }
        .as_bytes()
        .to_vec();
        v.push(0);
        v
    }

    /// Tulis-bersyarat D-12: nomor urut saat clipboard terbuka harus sama dengan harapan.
    pub fn expect_ok(expect: u64, seq: u64) -> bool {
        expect == seq
    }

    /// `clear_if_token`: token cocok DAN isi bertanda Tetituts.
    pub fn may_clear(token: u64, seq: u64, has_origin: bool) -> bool {
        token == seq && has_origin
    }

    /// UTF-16 `CF_UNICODETEXT` (berakhir NUL, CRLF) -> teks (LF). Dipotong di NUL pertama; surrogat
    /// yatim menjadi U+FFFD.
    pub fn clip_to_text(units: &[u16]) -> String {
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        String::from_utf16_lossy(&units[..end]).replace("\r\n", "\n")
    }

    /// Teks (LF atau CRLF) -> UTF-16 berakhir NUL dengan CRLF (LF telanjang menjadi CRLF; CRLF tetap).
    pub fn text_to_clip(text: &str) -> Vec<u16> {
        let mut out = Vec::with_capacity(text.len() + 1);
        let mut prev_cr = false;
        let mut buf = [0u16; 2];
        for ch in text.chars() {
            if ch == '\n' && !prev_cr {
                out.push(b'\r' as u16);
            }
            prev_cr = ch == '\r';
            out.extend_from_slice(ch.encode_utf16(&mut buf));
        }
        out.push(0);
        out
    }

    /// Byte (LE) -> unit UTF-16; byte ganjil di ujung dibuang.
    pub fn bytes_to_units(b: &[u8]) -> Vec<u16> {
        b.as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect()
    }

    pub fn units_to_bytes(u: &[u16]) -> Vec<u8> {
        u.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    /// `DROPFILES` (fWide=1) + tiap path berakhir NUL + NUL penutup daftar. Pemanggil menjamin path
    /// tak kosong dan tanpa NUL ([`valid_path`]).
    pub fn encode_dropfiles(files: &[Vec<u16>]) -> Vec<u8> {
        let mut out = Vec::with_capacity(DROPFILES_HEADER + 2);
        out.extend_from_slice(&(DROPFILES_HEADER as u32).to_le_bytes()); // pFiles
        out.extend_from_slice(&[0u8; 8]); // pt
        out.extend_from_slice(&0u32.to_le_bytes()); // fNC
        out.extend_from_slice(&1u32.to_le_bytes()); // fWide
        for f in files {
            out.extend_from_slice(&units_to_bytes(f));
            out.extend_from_slice(&[0, 0]);
        }
        out.extend_from_slice(&[0, 0]);
        out
    }

    /// Urai `DROPFILES`. `None` bila terpotong, `pFiles` di luar batas, atau bukan `fWide`.
    pub fn decode_dropfiles(b: &[u8]) -> Option<Vec<Vec<u16>>> {
        if b.len() < DROPFILES_HEADER {
            return None;
        }
        let rd = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let off = rd(0) as usize;
        if rd(16) == 0 || off < DROPFILES_HEADER || off > b.len() {
            return None;
        }
        let units = bytes_to_units(&b[off..]);
        let mut files = Vec::new();
        for s in units.split(|&u| u == 0) {
            if s.is_empty() {
                break; // NUL ganda = akhir daftar (atau data habis)
            }
            if files.len() >= 10_000 || s.len() > 32_767 {
                return None;
            }
            files.push(s.to_vec());
        }
        Some(files)
    }

    fn absolute_drive(w: &[u16]) -> bool {
        let c = |i: usize| w.get(i).copied();
        c(0).is_some_and(|u| (u as u8 as char).is_ascii_alphabetic() && u < 128)
            && c(1) == Some(b':' as u16)
            && matches!(c(2), Some(0x5C) | Some(0x2F))
    }

    /// Path boleh ditulis: tak kosong, tanpa NUL, dan absolut (`C:\...`, `\\server\...`, `\\?\...`).
    pub fn valid_path(w: &[u16]) -> bool {
        !w.contains(&0) && (absolute_drive(w) || w.starts_with(&[0x5C, 0x5C]))
    }

    /// Cache paths are canonicalized. Explorer can consume ordinary DOS and UNC paths in CF_HDROP.
    pub fn strip_shell_path_prefix(path: &mut Vec<u16>) {
        const BACKSLASH: u16 = b'\\' as u16;
        const VERBATIM: &[u16] = &[BACKSLASH, BACKSLASH, b'?' as u16, BACKSLASH];
        const UNC: &[u16] = &[b'U' as u16, b'N' as u16, b'C' as u16, BACKSLASH];
        const MAX_PATH: usize = 260;
        let Some(rest) = path.strip_prefix(VERBATIM) else {
            return;
        };
        let (prefix_len, replacement): (_, &[u16]) = if rest.starts_with(UNC) {
            (VERBATIM.len() + UNC.len(), &[BACKSLASH, BACKSLASH])
        } else if absolute_drive(rest) {
            (VERBATIM.len(), &[])
        } else {
            return;
        };
        if path.len() - prefix_len + replacement.len() >= MAX_PATH
            || path[prefix_len..]
                .split(|&unit| unit == BACKSLASH)
                .any(|part| matches!(part.last(), Some(0x20 | 0x2E)))
        {
            return;
        }
        path.splice(..prefix_len, replacement.iter().copied());
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn w(s: &str) -> Vec<u16> {
            s.encode_utf16().collect()
        }

        #[test]
        fn dropfiles_layout_and_roundtrip() {
            let files = vec![w(r"C:\a b\é.txt"), w(r"D:\日本語")];
            let b = encode_dropfiles(&files);
            assert_eq!(&b[..4], &20u32.to_le_bytes());
            assert_eq!(&b[4..16], &[0u8; 12]); // pt + fNC
            assert_eq!(&b[16..20], &1u32.to_le_bytes()); // fWide
            assert_eq!(&b[b.len() - 4..], &[0, 0, 0, 0]); // NUL ganda
            let expect_len = 20 + (files[0].len() + 1 + files[1].len() + 1 + 1) * 2;
            assert_eq!(b.len(), expect_len);
            assert_eq!(decode_dropfiles(&b), Some(files));
        }

        #[test]
        fn dropfiles_decode_rejects_bad_input() {
            assert_eq!(decode_dropfiles(&[0u8; 19]), None);
            let mut b = encode_dropfiles(&[w(r"C:\x")]);
            let mut ansi = b.clone();
            ansi[16] = 0; // bukan fWide
            assert_eq!(decode_dropfiles(&ansi), None);
            let mut far = b.clone();
            far[..4].copy_from_slice(&9999u32.to_le_bytes());
            assert_eq!(decode_dropfiles(&far), None);
            let mut low = b.clone();
            low[..4].copy_from_slice(&4u32.to_le_bytes());
            assert_eq!(decode_dropfiles(&low), None);
            // tanpa penutup NUL ganda dan byte ganjil: tetap terurai
            b.truncate(b.len() - 2);
            b.push(0xFF);
            assert_eq!(decode_dropfiles(&b), Some(vec![w(r"C:\x")]));
        }

        #[test]
        fn dropfiles_empty_list_and_pfiles_beyond_header() {
            let b = encode_dropfiles(&[]);
            assert_eq!(decode_dropfiles(&b), Some(vec![]));
            // pFiles menunjuk lewat header (ekstra byte pengisi)
            let mut p = encode_dropfiles(&[w(r"C:\x")]);
            p.splice(20..20, [0u8, 0u8]);
            p[..4].copy_from_slice(&22u32.to_le_bytes());
            assert_eq!(decode_dropfiles(&p), Some(vec![w(r"C:\x")]));
        }

        #[test]
        fn text_crlf_and_utf16() {
            assert_eq!(clip_to_text(&w("a\r\nb\0zzz")), "a\nb");
            assert_eq!(clip_to_text(&w("tanpa nul")), "tanpa nul");
            assert_eq!(clip_to_text(&[0xD800, 0x61]), "\u{FFFD}a");
            let t = "é 日本 😀\nx\r\ny\n\n";
            let c = text_to_clip(t);
            assert_eq!(*c.last().unwrap(), 0);
            assert_eq!(
                String::from_utf16(&c[..c.len() - 1]).unwrap(),
                "é 日本 😀\r\nx\r\ny\r\n\r\n"
            );
            assert_eq!(clip_to_text(&c), "é 日本 😀\nx\ny\n\n");
            assert_eq!(text_to_clip(""), vec![0]);
        }

        #[test]
        fn kind_prefers_files() {
            let a = Avail {
                text: true,
                hdrop: true,
                ..Avail::default()
            };
            assert_eq!(kind_of(&a), Some(Kind::Files));
            assert_eq!(
                kind_of(&Avail {
                    text: true,
                    ..Avail::default()
                }),
                Some(Kind::Text)
            );
            assert_eq!(kind_of(&Avail::default()), None);
        }

        #[test]
        fn sensitive_markers() {
            let none = |_: bool| -> Option<Vec<u8>> { panic!("tak boleh dibaca") };
            assert!(!sensitive(
                &Avail {
                    text: true,
                    ..Avail::default()
                },
                none
            ));
            assert!(sensitive(
                &Avail {
                    exclude: true,
                    ..Avail::default()
                },
                none
            ));
            let a = Avail {
                history: true,
                ..Avail::default()
            };
            assert!(sensitive(&a, |_| Some(0u32.to_le_bytes().to_vec())));
            assert!(!sensitive(&a, |_| Some(1u32.to_le_bytes().to_vec())));
            assert!(sensitive(&a, |_| None)); // tak terbaca = konservatif
            let c = Avail {
                cloud: true,
                ..Avail::default()
            };
            assert!(sensitive(&c, |h| {
                assert!(!h);
                Some(vec![0, 0, 0, 0])
            }));
            assert!(!flag_is_secret(&[0, 0])); // bukan DWORD utuh
        }

        #[test]
        fn origin_and_token_logic() {
            assert_eq!(origin_payload(""), b"default\0");
            assert_eq!(origin_payload("p1"), b"p1\0");
            assert!(expect_ok(7, 7) && !expect_ok(7, 8));
            assert!(may_clear(5, 5, true));
            assert!(!may_clear(5, 6, true));
            assert!(!may_clear(5, 5, false));
        }

        #[test]
        fn path_validation() {
            assert!(
                valid_path(&w(r"C:\a")) && valid_path(&w("C:/a")) && valid_path(&w(r"\\srv\s\a"))
            );
            assert!(valid_path(&w(r"\\?\C:\a")));
            assert!(!valid_path(&w("")) && !valid_path(&w("rel\\a")) && !valid_path(&w("C:a")));
            assert!(!valid_path(&[0x43, 0x3A, 0x5C, 0, 0x41]));
        }

        #[test]
        fn shell_clipboard_paths_use_conventional_prefixes_when_possible() {
            for (source, expected) in [
                (r"\\?\C:\cache\日本 😀.txt", r"C:\cache\日本 😀.txt"),
                (
                    r"\\?\UNC\server\share\cache.txt",
                    r"\\server\share\cache.txt",
                ),
                (r"C:\cache\item.txt", r"C:\cache\item.txt"),
                (r"\\?\Volume{guid}\item.txt", r"\\?\Volume{guid}\item.txt"),
                (r"\\?\C:\exact.\item.txt", r"\\?\C:\exact.\item.txt"),
            ] {
                let mut path = w(source);
                strip_shell_path_prefix(&mut path);
                assert_eq!(path, w(expected));
            }
            let mut long = w(&format!(r"\\?\C:\{}\item.txt", "a".repeat(248)));
            let expected = long.clone();
            strip_shell_path_prefix(&mut long);
            assert_eq!(long, expected);

            let mut path = w(r"\\?\C:\cache\");
            path.push(0xD800);
            strip_shell_path_prefix(&mut path);
            assert_eq!(path, [w(r"C:\cache\"), vec![0xD800]].concat());
        }
    }
}

#[cfg(windows)]
mod sys {
    use super::logic::{self, Avail, Kind};
    use crate::AdapterOpts;
    use std::ffi::OsString;
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;
    use std::time::Duration;
    use tetituts::ports::{
        ClipCaps, ClipContent, ClipMeta, ClipRead, ClipWriteError, ClipboardBackend,
    };
    use tetituts::proto::ClipKind;
    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HWND};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
        IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
    };
    use windows_sys::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE,
    };

    const OPEN_TRIES: u32 = 5;
    const OPEN_WAIT: Duration = Duration::from_millis(10);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// Id format terdaftar (stabil per proses; `RegisterClipboardFormatW` idempoten).
    fn reg(cell: &'static OnceLock<u32>, name: &str) -> u32 {
        *cell.get_or_init(|| {
            let w = wide(name);
            // SAFETY: `w` berakhir NUL dan hidup selama panggilan.
            unsafe { RegisterClipboardFormatW(w.as_ptr()) }
        })
    }

    fn fmt_origin() -> u32 {
        static C: OnceLock<u32> = OnceLock::new();
        reg(&C, logic::FORMAT_ORIGIN)
    }
    fn fmt_exclude() -> u32 {
        static C: OnceLock<u32> = OnceLock::new();
        reg(&C, logic::FORMAT_EXCLUDE)
    }
    fn fmt_history() -> u32 {
        static C: OnceLock<u32> = OnceLock::new();
        reg(&C, logic::FORMAT_HISTORY)
    }
    fn fmt_cloud() -> u32 {
        static C: OnceLock<u32> = OnceLock::new();
        reg(&C, logic::FORMAT_CLOUD)
    }

    fn available(f: u32) -> bool {
        // SAFETY: panggilan murni tanpa pointer; tidak butuh clipboard terbuka.
        f != 0 && unsafe { IsClipboardFormatAvailable(f) } != 0
    }

    fn avail() -> Avail {
        Avail {
            text: available(CF_UNICODETEXT as u32),
            hdrop: available(CF_HDROP as u32),
            exclude: available(fmt_exclude()),
            history: available(fmt_history()),
            cloud: available(fmt_cloud()),
            origin: available(fmt_origin()),
        }
    }

    fn seq() -> u64 {
        // SAFETY: panggilan murni.
        u64::from(unsafe { GetClipboardSequenceNumber() })
    }

    fn busy() -> io::Error {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            "Another application is using the clipboard",
        )
    }

    /// Clipboard terbuka; `Drop` menutup (dan menghancurkan jendela pemilik bila ada).
    struct Open {
        owner: HWND,
    }

    impl Open {
        /// `owner`: jendela pemilik (wajib untuk menulis); `false` = tanpa pemilik (baca).
        fn new(for_write: bool) -> io::Result<Open> {
            let owner = if for_write {
                let class = wide("STATIC");
                // SAFETY: kelas sistem STATIC; jendela message-only milik utas pemanggil, dihancurkan
                // di `Drop` pada utas yang sama.
                let h = unsafe {
                    CreateWindowExW(
                        0,
                        class.as_ptr(),
                        null(),
                        0,
                        0,
                        0,
                        0,
                        0,
                        HWND_MESSAGE,
                        null_mut(),
                        null_mut(),
                        null(),
                    )
                };
                if h.is_null() {
                    return Err(io::Error::last_os_error());
                }
                h
            } else {
                null_mut()
            };
            for i in 0..OPEN_TRIES {
                // SAFETY: `owner` null atau jendela valid milik utas ini.
                if unsafe { OpenClipboard(owner) } != 0 {
                    return Ok(Open { owner });
                }
                if i + 1 < OPEN_TRIES {
                    std::thread::sleep(OPEN_WAIT);
                }
            }
            if !owner.is_null() {
                // SAFETY: jendela milik kita, belum dihancurkan.
                unsafe { DestroyWindow(owner) };
            }
            Err(busy())
        }

        /// Salinan byte format `f` (`None` bila tak ada/gagal/melebihi batas aman).
        fn data(&self, f: u32) -> Option<Vec<u8>> {
            const MAX_CLIP_READ_BYTES: usize = 32 * 1024 * 1024;
            // SAFETY: clipboard terbuka (`self`). Handle milik clipboard; hanya dikunci/disalin/dibuka
            // kuncinya, tidak dibebaskan.
            unsafe {
                let h: HANDLE = GetClipboardData(f);
                if h.is_null() {
                    return None;
                }
                let size = GlobalSize(h);
                if size > MAX_CLIP_READ_BYTES {
                    return None;
                }
                let p = GlobalLock(h) as *const u8;
                if p.is_null() {
                    return None;
                }
                let v = std::slice::from_raw_parts(p, size).to_vec();
                GlobalUnlock(h);
                Some(v)
            }
        }

        /// `SetClipboardData` dengan salinan `bytes` (memori bergerak; milik OS bila berhasil).
        fn set(&self, f: u32, bytes: &[u8]) -> io::Result<()> {
            // SAFETY: clipboard terbuka. `h` ditulis dalam kunci, ukuran = `bytes.len()`; bila
            // `SetClipboardData` gagal, kepemilikan tetap pada kita dan dibebaskan.
            unsafe {
                let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1));
                if h.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let p = GlobalLock(h) as *mut u8;
                if p.is_null() {
                    let e = io::Error::last_os_error();
                    GlobalFree(h);
                    return Err(e);
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
                GlobalUnlock(h);
                if SetClipboardData(f, h).is_null() {
                    let e = io::Error::last_os_error();
                    GlobalFree(h);
                    return Err(e);
                }
            }
            Ok(())
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: clipboard dibuka oleh `new` di utas ini; jendela (bila ada) milik kita.
            unsafe {
                CloseClipboard();
                if !self.owner.is_null() {
                    DestroyWindow(self.owner);
                }
            }
        }
    }

    /// Rahasia: penanda DWORD dibaca hanya bila format ada; clipboard sibuk -> Err agar coba ulang, bukan palsu-rahasia.
    fn is_sensitive(a: &Avail) -> io::Result<bool> {
        if !a.history && !a.cloud {
            return Ok(a.exclude);
        }
        let open = Open::new(false)?;
        Ok(logic::sensitive(a, |history| {
            open.data(if history { fmt_history() } else { fmt_cloud() })
        }))
    }

    pub struct System {
        profile: String,
    }

    const _: fn() = || {
        fn assert_send<T: Send>() {}
        assert_send::<System>();
    };

    impl System {
        pub fn new(opts: &AdapterOpts) -> io::Result<System> {
            Ok(System {
                profile: opts.profile.clone(),
            })
        }

        /// Buka-tulis atomik; `fill` menulis isi setelah `EmptyClipboard`.
        fn write(
            &self,
            expect: u64,
            fill: impl FnOnce(&Open) -> io::Result<()>,
        ) -> Result<u64, ClipWriteError> {
            let origin_fmt = fmt_origin();
            if origin_fmt == 0 {
                return Err(ClipWriteError::Io(io::Error::other(
                    "Clipboard: could not register the marker format",
                )));
            }
            let o = Open::new(true).map_err(ClipWriteError::Io)?;
            if !logic::expect_ok(expect, seq()) {
                return Err(ClipWriteError::Changed);
            }
            // SAFETY: clipboard terbuka oleh `o`.
            if unsafe { EmptyClipboard() } == 0 {
                return Err(ClipWriteError::Io(io::Error::last_os_error()));
            }
            fill(&o).map_err(ClipWriteError::Io)?;
            o.set(origin_fmt, &logic::origin_payload(&self.profile))
                .map_err(ClipWriteError::Io)?;
            Ok(seq())
        }
    }

    impl ClipboardBackend for System {
        fn caps(&self) -> ClipCaps {
            ClipCaps {
                text: true,
                files: true,
            }
        }

        fn change_token(&self) -> u64 {
            seq()
        }

        fn peek(&self) -> io::Result<ClipMeta> {
            // Token dan status dibaca konsisten (coba ulang sekali bila berubah di tengah).
            for _ in 0..2 {
                let token = seq();
                let a = avail();
                let sensitive = is_sensitive(&a)?;
                if seq() != token {
                    continue;
                }
                let kind = logic::kind_of(&a).map(|k| match k {
                    Kind::Files => ClipKind::Files { count: 0, total: 0 },
                    Kind::Text => ClipKind::Text { bytes: 0 },
                });
                return Ok(ClipMeta {
                    token,
                    kind,
                    sensitive,
                    ours: a.origin,
                });
            }
            Err(io::Error::from(io::ErrorKind::WouldBlock))
        }

        fn read(&self) -> io::Result<ClipRead> {
            let o = Open::new(false)?;
            let token = seq();
            let a = avail();
            let sensitive = logic::sensitive(&a, |history| {
                o.data(if history { fmt_history() } else { fmt_cloud() })
            });
            let mut content = ClipContent::Empty;
            if a.hdrop {
                let files: Vec<PathBuf> = o
                    .data(CF_HDROP as u32)
                    .and_then(|b| logic::decode_dropfiles(&b))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|w| PathBuf::from(OsString::from_wide(&w)))
                    .collect();
                if !files.is_empty() {
                    content = ClipContent::Files(files);
                }
            }
            if content == ClipContent::Empty && a.text {
                if let Some(b) = o.data(CF_UNICODETEXT as u32) {
                    content = ClipContent::Text(logic::clip_to_text(&logic::bytes_to_units(&b)));
                }
            }
            Ok(ClipRead {
                token,
                content,
                sensitive,
                ours: a.origin,
            })
        }

        fn write_text(&mut self, text: &str, expect: u64) -> Result<u64, ClipWriteError> {
            let bytes = logic::units_to_bytes(&logic::text_to_clip(text));
            self.write(expect, |o| o.set(CF_UNICODETEXT as u32, &bytes))
        }

        fn write_files(&mut self, paths: &[PathBuf], expect: u64) -> Result<u64, ClipWriteError> {
            let invalid =
                |m: String| ClipWriteError::Io(io::Error::new(io::ErrorKind::InvalidInput, m));
            if paths.is_empty() {
                return Err(invalid("Clipboard: the file list is empty".into()));
            }
            let mut files = Vec::with_capacity(paths.len());
            for p in paths {
                let mut w: Vec<u16> = p.as_os_str().encode_wide().collect();
                if !logic::valid_path(&w) {
                    return Err(invalid(format!(
                        "Clipboard: the path must be absolute and contain no NUL characters: {}",
                        p.display()
                    )));
                }
                for u in &mut w {
                    if *u == b'/' as u16 {
                        *u = b'\\' as u16;
                    }
                }
                logic::strip_shell_path_prefix(&mut w);
                files.push(w);
            }
            let bytes = logic::encode_dropfiles(&files);
            self.write(expect, |o| o.set(CF_HDROP as u32, &bytes))
        }

        fn clear_if_token(&mut self, token: u64) -> io::Result<bool> {
            let _o = Open::new(true)?;
            if !logic::may_clear(token, seq(), available(fmt_origin())) {
                return Ok(false);
            }
            // SAFETY: clipboard terbuka oleh `_o`.
            if unsafe { EmptyClipboard() } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(true)
        }
    }
}

#[cfg(windows)]
pub use sys::System;
