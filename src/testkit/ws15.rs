//! Pembantu tes milik WS-15 (G-1). Didaftarkan WS-00 agar registri testkit tidak
//! perlu berubah; isi ditulis WS-15. Murni (std, plus rustix di Unix); tanpa panic
//! di jalur non-tes: semua galat dikembalikan sebagai `io::Result`.
//!
//! API:
//! - [`TreeItem`] dan [`make_tree`]`(root, &[TreeItem]) -> io::Result<()>`: membuat
//!   pohon uji di bawah `root` (berkas berisi byte, direktori, tautan simbolis).
//!   Jalur relatif memakai `/`; direktori induk dibuat otomatis; `Symlink` memakai
//!   target apa adanya (Unix; di non-Unix mengembalikan `Unsupported`).
//! - [`NFC_NAME`], [`NFD_NAME`], [`EMOJI_NAME`]: nama Unicode untuk uji. Pada APFS
//!   (menjaga bentuk normalisasi tetapi tidak membedakannya) NFC dan NFD tidak
//!   boleh berada dalam satu direktori; letakkan di direktori berbeda.
//! - [`sample_tree`]`(root)`: pohon contoh (berkas kosong, tiga level, direktori
//!   kosong, Unicode NFC/NFD/emoji di direktori terpisah, tautan simbolis).
//! - [`tree_digest`]`(root)`: peta jalur relatif -> `None` (direktori) atau SHA-256
//!   isi (berkas); tautan simbolis dilewati. Untuk membandingkan sumber dan tujuan.
//! - [`with_nofile_limit`]`(limit, f) -> io::Result<R>` (hanya Unix): menurunkan soft
//!   `RLIMIT_NOFILE` ke `min(limit, hard)` selama `f`, memulihkan setelahnya (juga
//!   saat `f` panik, lewat guard Drop). Batas bersifat per proses dan
//!   diserialkan lewat kunci internal antar pemanggil fungsi ini; tes lain yang
//!   berjalan bersamaan ikut terpengaruh, jadi jalankan dengan `--test-threads=1`.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

/// "café" dengan U+00E9 (bentuk NFC).
pub const NFC_NAME: &str = "caf\u{e9}.txt";
/// "café" dengan `e` + U+0301 (bentuk NFD).
pub const NFD_NAME: &str = "cafe\u{301}.txt";
/// Nama berisi emoji dan aksara CJK.
pub const EMOJI_NAME: &str = "\u{1F980}-kepiting-\u{732B}.txt";

/// Satu butir pohon uji; jalur relatif terhadap `root`, dipisah `/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeItem {
    File(String, Vec<u8>),
    Dir(String),
    /// `Symlink(jalur_tautan, target)`.
    Symlink(String, String),
}

impl TreeItem {
    pub fn file(path: &str, bytes: &[u8]) -> Self {
        TreeItem::File(path.to_owned(), bytes.to_vec())
    }
    pub fn dir(path: &str) -> Self {
        TreeItem::Dir(path.to_owned())
    }
    pub fn symlink(path: &str, target: &str) -> Self {
        TreeItem::Symlink(path.to_owned(), target.to_owned())
    }
}

fn rel_ok(path: &str) -> io::Result<()> {
    if path.is_empty()
        || path.starts_with('/')
        || path
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("jalur butir uji tidak sah: {path:?}"),
        ));
    }
    Ok(())
}

/// Membuat butir-butir pada `root` (harus sudah ada) sesuai urutan.
pub fn make_tree(root: &Path, items: &[TreeItem]) -> io::Result<()> {
    for item in items {
        match item {
            TreeItem::File(path, bytes) => {
                rel_ok(path)?;
                let full = root.join(path);
                if let Some(parent) = full.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(full, bytes)?;
            }
            TreeItem::Dir(path) => {
                rel_ok(path)?;
                fs::create_dir_all(root.join(path))?;
            }
            TreeItem::Symlink(path, target) => {
                rel_ok(path)?;
                let full = root.join(path);
                if let Some(parent) = full.parent() {
                    fs::create_dir_all(parent)?;
                }
                make_symlink(target, &full)?;
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn make_symlink(target: &str, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn make_symlink(_target: &str, _link: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "tautan simbolis tidak didukung di platform ini",
    ))
}

/// Pohon contoh di bawah `root`:
/// `kosong.bin` (0 byte), `a/b/c/dalam.txt`, `a/b/kosong/`, `isi.txt`,
/// `nfc/<NFC_NAME>`, `nfd/<NFD_NAME>`, `emoji/<EMOJI_NAME>`, dan (Unix)
/// tautan `tautan -> isi.txt`.
pub fn sample_tree(root: &Path) -> io::Result<()> {
    let mut items = vec![
        TreeItem::file("kosong.bin", b""),
        TreeItem::file("isi.txt", b"halo tetituts\n"),
        TreeItem::file("a/b/c/dalam.txt", b"dalam sekali"),
        TreeItem::dir("a/b/kosong"),
        TreeItem::file(&format!("nfc/{NFC_NAME}"), b"nfc"),
        TreeItem::file(&format!("nfd/{NFD_NAME}"), b"nfd"),
        TreeItem::file(&format!("emoji/{EMOJI_NAME}"), b"emoji"),
    ];
    if cfg!(unix) {
        items.push(TreeItem::symlink("tautan", "isi.txt"));
    }
    make_tree(root, &items)
}

/// Peta seluruh isi di bawah `root`: jalur relatif ber-`/` -> `None` untuk
/// direktori, `Some(sha256)` untuk berkas. Tautan simbolis dan berkas khusus
/// dilewati. Nama harus UTF-8.
pub fn tree_digest(root: &Path) -> io::Result<BTreeMap<String, Option<[u8; 32]>>> {
    fn walk(
        dir: &Path,
        prefix: &str,
        out: &mut BTreeMap<String, Option<[u8; 32]>>,
    ) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "nama bukan UTF-8 pada pohon uji",
                )
            })?;
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let kind = entry.file_type()?;
            if kind.is_dir() {
                out.insert(rel.clone(), None);
                walk(&entry.path(), &rel, out)?;
            } else if kind.is_file() {
                out.insert(rel, Some(Sha256::digest(fs::read(entry.path())?).into()));
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(root, "", &mut out)?;
    Ok(out)
}

#[cfg(unix)]
static NOFILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(unix)]
struct RestoreNofile(rustix::process::Rlimit);

#[cfg(unix)]
impl Drop for RestoreNofile {
    fn drop(&mut self) {
        let _ = rustix::process::setrlimit(rustix::process::Resource::Nofile, self.0);
    }
}

/// Menjalankan `f` dengan soft `RLIMIT_NOFILE` diturunkan ke `min(limit, hard)`.
/// Satu-satunya penurun `RLIMIT_NOFILE` di tes (satu kunci `NOFILE_LOCK`), supaya
/// tes paralel tidak memulihkan batas secara silang.
#[cfg(unix)]
pub fn with_nofile_limit<R>(limit: u64, f: impl FnOnce() -> R) -> io::Result<R> {
    use rustix::process::{getrlimit, setrlimit, Resource, Rlimit};
    let _lock = NOFILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let old = getrlimit(Resource::Nofile);
    let new_soft = match old.maximum {
        Some(max) => limit.min(max),
        None => limit,
    };
    setrlimit(
        Resource::Nofile,
        Rlimit {
            current: Some(new_soft),
            maximum: old.maximum,
        },
    )
    .map_err(io::Error::from)?;
    let _restore = RestoreNofile(old);
    Ok(f())
}
