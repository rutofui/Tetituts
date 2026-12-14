//! Clipboard Wayland melalui protokol data-control.
//!
//! C1 = protokol data-control latar belakang (`ext_data_control_v1`, cadangan
//! `zwlr_data_control_manager_v1`), satu utas event pada koneksi Wayland sendiri (`os.rs`, hanya
//! Linux). Jika tak tersedia, C2 meminta akses Clipboard pada sesi RemoteDesktop
//! yang sama. Tanpa izin atau dukungan portal = C3: `caps()` default,
//! `change_token()` = 0 konstan, operasi lain `Unsupported`; tidak ada polling/akses latar belakang
//! di jalur itu.
//!
//! KONSTRUKTOR BEKU: `wayland::clipboard::System::new(opts: &AdapterOpts) -> io::Result<System>`
//! (impl `ClipboardBackend`). Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Keputusan konstruktor: gagal sambung/tanpa manajer = `Ok` dengan C3 (bukan `Err`), sehingga
//! `caps()` tetap jujur dan `mod.rs` tidak perlu memakai komponen nol. Konstruktor melakukan
//! roundtrip registri + satu roundtrip seleksi awal secara sinkron (singkat; compositor yang macet
//! menahan konstruktor, sama seperti semua klien Wayland).
//!
//! Aturan (semua murni dan dites di host; `os.rs` hanya memakainya):
//! - Token: mulai 1 (0 hanya C3), naik tiap event `selection`; tulisan/hapusan sendiri menaikkan
//!   sekali dan gema `selection` dari compositor atas tulisan itu TIDAK menaikkan lagi.
//! - `peek` hanya dari daftar MIME: berkas (`text/uri-list` atau `x-special/gnome-copied-files`)
//!   didahulukan, `Files{count:0,total:0}` = jumlah/ukuran tak diketahui tanpa membaca; teks
//!   (`text/plain;charset=utf-8`, `UTF8_STRING`, `text/plain`) = `Text{bytes:0}`; selain itu `None`.
//! - `sensitive` = MIME `x-kde-passwordManagerHint` ada (nilai "secret" tidak dibaca di `peek`;
//!   semua pengelola sandi mengisi "secret"). `ours` = MIME `application/x-tetituts-origin` ada
//!   (berisi nama profil penulis; profil lain di sesi yang sama juga dihitung `ours`, aman: tidak
//!   diumumkan ulang).
//! - T-12: periksa-lalu-tulis dilakukan di bawah satu kunci, tetapi seleksi asing yang sudah dikirim
//!   compositor namun belum dibaca utas event tetap bisa tertimpa (jendela perlombaan di compositor,
//!   tidak dapat ditutup dari klien).
//! - T-13: isi yang kita tulis hilang saat proses keluar (pemilik seleksi harus hidup).
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::AdapterOpts;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tetituts::ports::{
    ClipCaps, ClipContent, ClipMeta, ClipRead, ClipWriteError, ClipboardBackend,
};
use tetituts::proto::ClipKind;

#[cfg(target_os = "linux")]
mod os;
#[cfg(target_os = "linux")]
pub(super) mod portal;

const MIME_TEXT_UTF8: &str = "text/plain;charset=utf-8";
const MIME_UTF8_STRING: &str = "UTF8_STRING";
const MIME_TEXT_PLAIN: &str = "text/plain";
const MIME_URI_LIST: &str = "text/uri-list";
const MIME_GNOME_FILES: &str = "x-special/gnome-copied-files";
const MIME_ORIGIN: &str = "application/x-tetituts-origin";
const MIME_SENSITIVE: &str = "x-kde-passwordManagerHint";

/// Urutan preferensi pembacaan teks.
const TEXT_MIMES: [&str; 3] = [MIME_TEXT_UTF8, MIME_UTF8_STRING, MIME_TEXT_PLAIN];

/// Batas teks = batas inti; daftar URI dibatasi sendiri (kira-kira 40.000 berkas).
const MAX_TEXT: usize = tetituts::clipboard::MAX_TEXT_BYTES;
const MAX_URI_LIST: usize = 4 * 1024 * 1024;
/// Tenggat satu `receive` (pemilik seleksi yang macet tidak boleh menahan engine).
const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// (MIME, isi) yang dilayani sumber data kita.
type Payload = Vec<(&'static str, Vec<u8>)>;

fn has_mime(mimes: &[String], want: &str) -> bool {
    mimes.iter().any(|m| m.eq_ignore_ascii_case(want))
}

/// MIME teks terbaik yang ditawarkan, sesuai urutan `TEXT_MIMES`.
fn pick_text_mime(mimes: &[String]) -> Option<&'static str> {
    TEXT_MIMES.into_iter().find(|w| has_mime(mimes, w))
}

fn has_files(mimes: &[String]) -> bool {
    has_mime(mimes, MIME_URI_LIST) || has_mime(mimes, MIME_GNOME_FILES)
}

struct Classified {
    kind: Option<ClipKind>,
    sensitive: bool,
    ours: bool,
}

fn classify(mimes: &[String]) -> Classified {
    let kind = if has_files(mimes) {
        Some(ClipKind::Files { count: 0, total: 0 })
    } else if pick_text_mime(mimes).is_some() {
        Some(ClipKind::Text { bytes: 0 })
    } else {
        None
    };
    Classified {
        kind,
        sensitive: has_mime(mimes, MIME_SENSITIVE),
        ours: has_mime(mimes, MIME_ORIGIN),
    }
}

// ------------------------------------------------------------------ text/uri-list

fn encode_uri(path: &Path) -> String {
    let mut s = String::from("file://");
    for &b in path.as_os_str().as_encoded_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                s.push(b as char)
            }
            _ => {
                let _ = write!(s, "%{b:02X}");
            }
        }
    }
    s
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// `file://[localhost]/jalan%20x` -> jalur mutlak; selain itu (skema lain, host jauh, `%` rusak,
/// NUL, jalur relatif) `None`.
fn decode_uri(line: &str) -> Option<PathBuf> {
    line.get(..7)
        .filter(|p| p.eq_ignore_ascii_case("file://"))?;
    let rest = &line[7..];
    let path = match rest.strip_prefix('/') {
        Some(_) => rest,
        None => {
            let (host, _) = rest.split_once('/')?;
            if !host.eq_ignore_ascii_case("localhost") {
                return None;
            }
            &rest[host.len()..]
        }
    };
    if path.contains(['?', '#']) {
        return None;
    }
    let mut out = Vec::with_capacity(path.len());
    let mut it = path.bytes();
    while let Some(b) = it.next() {
        if b == b'%' {
            out.push(hex(it.next()?)? << 4 | hex(it.next()?)?);
        } else {
            out.push(b);
        }
    }
    if out.contains(&0) {
        return None;
    }
    crate::unix_path(out)
}

/// Penguraian toleran: baris kosong, komentar `#`, dan baris bukan `file://` (mis. "copy" pada
/// `x-special/gnome-copied-files`) dilewati.
fn decode_uri_list(text: &str) -> Vec<PathBuf> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(decode_uri)
        .collect()
}

/// Keep the two transports identical for URI lists, text limits and origin markers.
fn read_selection(
    token: u64,
    mimes: Option<&[String]>,
    mut fetch: impl FnMut(&str, usize) -> io::Result<Vec<u8>>,
) -> io::Result<ClipRead> {
    let info = mimes.map(classify);
    let (sensitive, ours) = info
        .as_ref()
        .map_or((false, false), |c| (c.sensitive, c.ours));
    let done = |content| {
        Ok(ClipRead {
            token,
            content,
            sensitive,
            ours,
        })
    };
    let Some(mimes) = mimes else {
        return done(ClipContent::Empty);
    };
    // Berkas didahulukan; uri-list tanpa satu pun `file://` lokal jatuh ke teks.
    for m in [MIME_URI_LIST, MIME_GNOME_FILES] {
        if has_mime(mimes, m) {
            let bytes = fetch(m, MAX_URI_LIST)?;
            let paths: Vec<PathBuf> = decode_uri_list(&String::from_utf8_lossy(&bytes));
            if !paths.is_empty() {
                return done(ClipContent::Files(paths));
            }
        }
    }
    let Some(m) = pick_text_mime(mimes) else {
        return done(ClipContent::Empty);
    };
    let bytes = fetch(m, MAX_TEXT)?;
    let text = String::from_utf8(bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Clipboard: the text is not valid UTF-8",
        )
    })?;
    done(if text.is_empty() {
        ClipContent::Empty
    } else {
        ClipContent::Text(text)
    })
}

// ------------------------------------------------------------------ payload

fn text_payload(text: &str, profile: &str) -> Payload {
    let b = text.as_bytes();
    vec![
        (MIME_TEXT_UTF8, b.to_vec()),
        (MIME_UTF8_STRING, b.to_vec()),
        (MIME_TEXT_PLAIN, b.to_vec()),
        (MIME_ORIGIN, profile.as_bytes().to_vec()),
    ]
}

/// Jalur harus mutlak dan tidak kosong (kontrak `write_files`).
fn files_payload(paths: &[PathBuf], profile: &str) -> io::Result<Payload> {
    if paths.is_empty()
        || paths
            .iter()
            .any(|p| !p.as_os_str().as_encoded_bytes().starts_with(b"/"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Clipboard: the file list is empty or contains a relative path",
        ));
    }
    let uris: Vec<String> = paths.iter().map(|p| encode_uri(p)).collect();
    let uri_list: String = uris.iter().map(|u| format!("{u}\r\n")).collect();
    let gnome = format!("copy\n{}", uris.join("\n"));
    Ok(vec![
        (MIME_URI_LIST, uri_list.into_bytes()),
        (MIME_GNOME_FILES, gnome.into_bytes()),
        (MIME_ORIGIN, profile.as_bytes().to_vec()),
    ])
}

// ------------------------------------------------------------------ token

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Echo {
    /// Setelah tulis: gema `selection(Some)` yang memuat MIME asal.
    Ours,
    /// Setelah hapus: gema `selection(None)`.
    Cleared,
}

#[derive(Debug)]
struct TokenState {
    token: u64,
    pending: Option<Echo>,
}

impl TokenState {
    fn new() -> Self {
        Self {
            token: 1,
            pending: None,
        }
    }

    /// Event `selection` (daftar MIME tawaran, `None` = kosong). `true` bila token naik.
    /// ponytail: tanpa gema dari compositor, `pending` bertahan sampai event berikutnya; seleksi
    /// asing dari instans Tetituts lain tepat setelah itu bisa tertelan. Perbaikan: nonce per tulisan.
    fn on_selection(&mut self, mimes: Option<&[String]>) -> bool {
        let echo = match (self.pending.take(), mimes) {
            (Some(Echo::Ours), Some(m)) => has_mime(m, MIME_ORIGIN),
            (Some(Echo::Cleared), None) => true,
            _ => false,
        };
        if !echo {
            self.token += 1;
        }
        !echo
    }

    fn is(&self, expect: u64) -> bool {
        self.token == expect
    }

    fn on_own_write(&mut self) -> u64 {
        self.pending = Some(Echo::Ours);
        self.token += 1;
        self.token
    }

    fn on_own_clear(&mut self) {
        self.pending = Some(Echo::Cleared);
        self.token += 1;
    }
}

// ------------------------------------------------------------------ baca pipa

/// Both transports use non-blocking pipes. Dropping a timed out future
/// closes the descriptor even if the other application never closes its end.
#[cfg(target_os = "linux")]
fn read_limited(
    reader: impl Into<std::os::fd::OwnedFd>,
    cap: usize,
    timeout: Duration,
) -> io::Result<Vec<u8>> {
    use futures_lite::io::AsyncReadExt;
    let file = async_io::Async::new(std::fs::File::from(reader.into()))?;
    zbus::block_on(futures_lite::future::or(
        async {
            let mut bytes = Vec::new();
            file.take(cap as u64 + 1).read_to_end(&mut bytes).await?;
            if bytes.len() > cap {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Clipboard data exceeds the limit",
                ));
            }
            Ok(bytes)
        },
        async {
            async_io::Timer::after(timeout).await;
            Err(io::ErrorKind::TimedOut.into())
        },
    ))
}

#[cfg(target_os = "linux")]
async fn write_pipe(fd: std::os::fd::OwnedFd, bytes: &[u8]) -> io::Result<()> {
    use futures_lite::io::AsyncWriteExt;
    let mut file = async_io::Async::new(std::fs::File::from(fd))?;
    futures_lite::future::or(file.write_all(bytes), async {
        async_io::Timer::after(READ_TIMEOUT).await;
        Err(io::ErrorKind::TimedOut.into())
    })
    .await
}

// ------------------------------------------------------------------ System

pub struct System {
    /// `None` = C3 (tanpa koneksi Wayland atau No data-control manager, atau bukan Linux).
    inner: Option<Box<dyn ClipboardBackend>>,
}

#[cfg(target_os = "linux")]
fn connect(opts: &AdapterOpts) -> Option<Box<dyn ClipboardBackend>> {
    os::Client::connect(&opts.profile)
        .ok()
        .map(|c| Box::new(c) as Box<dyn ClipboardBackend>)
}

#[cfg(not(target_os = "linux"))]
fn connect(_opts: &AdapterOpts) -> Option<Box<dyn ClipboardBackend>> {
    None
}

impl System {
    #[cfg(target_os = "linux")]
    pub(super) fn portal_fallback(&mut self, opts: &AdapterOpts) -> Option<portal::Client> {
        if self.inner.is_some() {
            return None;
        }
        let client = portal::Client::new(&opts.profile);
        self.inner = Some(Box::new(client.clone()));
        Some(client)
    }

    pub fn new(opts: &AdapterOpts) -> io::Result<System> {
        Ok(System {
            inner: connect(opts),
        })
    }

    fn live(&self) -> io::Result<&dyn ClipboardBackend> {
        self.inner.as_deref().ok_or_else(unsupported)
    }

    fn live_mut(&mut self) -> Result<&mut dyn ClipboardBackend, ClipWriteError> {
        match self.inner.as_deref_mut() {
            Some(b) => Ok(b),
            None => Err(ClipWriteError::Io(unsupported())),
        }
    }
}

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "Wayland clipboard: no data-control manager (C3)",
    )
}

impl ClipboardBackend for System {
    fn caps(&self) -> ClipCaps {
        self.inner.as_ref().map(|b| b.caps()).unwrap_or_default()
    }

    fn change_token(&self) -> u64 {
        self.inner.as_ref().map_or(0, |b| b.change_token())
    }

    fn peek(&self) -> io::Result<ClipMeta> {
        self.live()?.peek()
    }

    fn read(&self) -> io::Result<ClipRead> {
        self.live()?.read()
    }

    fn write_text(&mut self, text: &str, expect: u64) -> Result<u64, ClipWriteError> {
        self.live_mut()?.write_text(text, expect)
    }

    fn write_files(&mut self, paths: &[PathBuf], expect: u64) -> Result<u64, ClipWriteError> {
        self.live_mut()?.write_files(paths, expect)
    }

    fn clear_if_token(&mut self, token: u64) -> io::Result<bool> {
        match self.inner.as_deref_mut() {
            Some(b) => b.clear_if_token(token),
            None => Err(unsupported()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn c3_is_inert_and_honest() {
        let mut s = System { inner: None };
        assert_eq!(s.caps(), ClipCaps::default());
        assert_eq!(s.change_token(), 0);
        assert_eq!(s.peek().unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert_eq!(s.read().unwrap_err().kind(), io::ErrorKind::Unsupported);
        for r in [s.write_text("x", 0), s.write_files(&[], 0)] {
            match r {
                Err(ClipWriteError::Io(e)) => assert_eq!(e.kind(), io::ErrorKind::Unsupported),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(
            s.clear_if_token(0).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }

    #[test]
    fn new_never_fails_and_is_c3_without_wayland() {
        // Di host tanpa compositor Wayland (CI/macOS) konstruktor tetap Ok dan jujur.
        let s = System::new(&AdapterOpts::new("tes")).unwrap();
        if s.inner.is_none() {
            assert_eq!(s.caps(), ClipCaps::default());
            assert_eq!(s.change_token(), 0);
        }
    }

    #[test]
    fn classify_kinds() {
        let c = classify(&m(&["text/plain;charset=utf-8", "text/html"]));
        assert_eq!(c.kind, Some(ClipKind::Text { bytes: 0 }));
        assert!(!c.sensitive && !c.ours);
        let c = classify(&m(&["UTF8_STRING"]));
        assert_eq!(c.kind, Some(ClipKind::Text { bytes: 0 }));
        let c = classify(&m(&["TEXT/PLAIN"]));
        assert_eq!(c.kind, Some(ClipKind::Text { bytes: 0 }));
        // berkas didahulukan atas teks
        let c = classify(&m(&["text/plain", "text/uri-list"]));
        assert_eq!(c.kind, Some(ClipKind::Files { count: 0, total: 0 }));
        let c = classify(&m(&["x-special/gnome-copied-files"]));
        assert_eq!(c.kind, Some(ClipKind::Files { count: 0, total: 0 }));
        // gambar saja / kosong / STRING lama saja = None (C7)
        assert_eq!(classify(&m(&["image/png"])).kind, None);
        assert_eq!(classify(&m(&[])).kind, None);
        assert_eq!(classify(&m(&["STRING"])).kind, None);
    }

    #[test]
    fn classify_sensitive_and_ours() {
        let c = classify(&m(&[
            "text/plain",
            "x-kde-passwordManagerHint",
            "application/x-tetituts-origin",
        ]));
        assert!(c.sensitive && c.ours);
        assert_eq!(c.kind, Some(ClipKind::Text { bytes: 0 }));
    }

    #[test]
    fn pick_text_mime_order() {
        assert_eq!(
            pick_text_mime(&m(&[
                "text/plain",
                "UTF8_STRING",
                "text/plain;charset=utf-8"
            ])),
            Some(MIME_TEXT_UTF8)
        );
        assert_eq!(
            pick_text_mime(&m(&["text/plain", "UTF8_STRING"])),
            Some(MIME_UTF8_STRING)
        );
        assert_eq!(pick_text_mime(&m(&["text/html"])), None);
    }

    #[test]
    fn uri_roundtrip_with_percent_encoding() {
        let paths = vec![
            PathBuf::from("/home/u/a b.txt"),
            PathBuf::from("/tmp/%25 #? é/ü.png"),
            #[cfg(unix)]
            crate::unix_path(b"/tmp/\xff\xfe".to_vec()).unwrap(),
        ];
        let p = files_payload(&paths, "prof").unwrap();
        let uri_list = String::from_utf8(p[0].1.clone()).unwrap();
        assert!(uri_list.starts_with("file:///home/u/a%20b.txt\r\n"));
        assert!(uri_list.ends_with("\r\n"));
        assert_eq!(decode_uri_list(&uri_list), paths);
        // gnome: "copy" lalu URI dipisah \n tanpa \n akhir
        let gnome = String::from_utf8(p[1].1.clone()).unwrap();
        assert!(gnome.starts_with("copy\nfile://") && !gnome.ends_with('\n'));
        assert_eq!(decode_uri_list(&gnome), paths);
        assert_eq!(p[2], (MIME_ORIGIN, b"prof".to_vec()));
    }

    #[test]
    fn uri_decode_rejects_and_skips() {
        let text = "# komentar\r\n\r\nfile://localhost/a%20b\r\nfile:///c\r\n\
                    http://x/y\r\nfile://host/z\r\nfile:///bad%2\r\nfile:///bad%zz\r\nfile:///nul%00\r\nfile://relatif\r\nFILE:///d";
        assert_eq!(
            decode_uri_list(text),
            vec![
                PathBuf::from("/a b"),
                PathBuf::from("/c"),
                PathBuf::from("/d")
            ]
        );
        assert!(decode_uri_list("").is_empty());
    }

    #[test]
    fn files_payload_validates() {
        assert!(files_payload(&[], "p").is_err());
        assert!(files_payload(&[PathBuf::from("rel/x")], "p").is_err());
    }

    #[test]
    fn text_payload_serves_three_mimes_and_origin() {
        let p = text_payload("héllo", "prof");
        let mimes: Vec<&str> = p.iter().map(|(m, _)| *m).collect();
        assert_eq!(
            mimes,
            [
                MIME_TEXT_UTF8,
                MIME_UTF8_STRING,
                MIME_TEXT_PLAIN,
                MIME_ORIGIN
            ]
        );
        assert!(p[..3].iter().all(|(_, b)| b == "héllo".as_bytes()));
        // yang kita tulis terbaca sebagai milik kita bila MIME-nya dikembalikan compositor
        let back: Vec<String> = mimes.iter().map(|s| s.to_string()).collect();
        let c = classify(&back);
        assert!(c.ours && !c.sensitive);
        assert_eq!(c.kind, Some(ClipKind::Text { bytes: 0 }));
    }

    #[test]
    fn token_rules() {
        let mut t = TokenState::new();
        assert_eq!(t.token, 1);
        // seleksi asing menaikkan
        assert!(t.on_selection(Some(&m(&["text/plain"]))));
        assert_eq!(t.token, 2);
        assert!(t.is(2) && !t.is(1));
        // tulis sendiri: naik sekali, gema tidak menaikkan lagi
        assert_eq!(t.on_own_write(), 3);
        assert!(!t.on_selection(Some(&m(&["text/plain", MIME_ORIGIN]))));
        assert_eq!(t.token, 3);
        // setelah gema, seleksi asing naik lagi
        assert!(t.on_selection(Some(&m(&["text/plain"]))));
        assert_eq!(t.token, 4);
        // tulis, tapi yang datang seleksi asing (tanpa MIME asal): naik
        t.on_own_write();
        assert_eq!(t.token, 5);
        assert!(t.on_selection(Some(&m(&["text/plain"]))));
        assert_eq!(t.token, 6);
        // hapus sendiri: gema None tidak menaikkan; Some menaikkan
        t.on_own_clear();
        assert_eq!(t.token, 7);
        assert!(!t.on_selection(None));
        assert_eq!(t.token, 7);
        t.on_own_clear();
        assert!(t.on_selection(Some(&m(&["text/plain"]))));
        assert_eq!(t.token, 9);
        // seleksi kosong tanpa penantian naik
        assert!(t.on_selection(None));
        assert_eq!(t.token, 10);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn read_limited_caps_and_times_out() {
        let (r, mut w) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = w.write_all(b"halo");
        });
        assert_eq!(
            read_limited(r, 16, Duration::from_secs(5)).unwrap(),
            b"halo"
        );

        // tepat di batas lulus, satu lebih ditolak
        let (r, mut w) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = w.write_all(&[b'x'; 5]);
        });
        assert_eq!(read_limited(r, 5, Duration::from_secs(5)).unwrap().len(), 5);
        let (r, mut w) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = w.write_all(&[b'x'; 6]);
        });
        assert_eq!(
            read_limited(r, 5, Duration::from_secs(5))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );

        // penulis macet (pipa tetap terbuka) -> TimedOut
        let (r, w) = std::io::pipe().unwrap();
        let e = read_limited(r, 5, Duration::from_millis(50)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        drop(w);
    }
}
