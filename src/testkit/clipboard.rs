//! `MemoryClipboard`: `ClipboardBackend` dalam memori (murni).
//!
//! Token naik tiap perubahan isi (penulisan lewat backend, perubahan
//! "eksternal" lewat `ClipHandle`, atau `clear_if_token` yang berhasil).
//! `write_*` hanya bila `token == expect`; selain itu `ClipWriteError::Changed`.
//! Penulisan lewat backend menandai `ours = true, sensitive = false`;
//! perubahan eksternal menandai `ours = false`.
//! `peek` untuk papan klip kosong melaporkan `kind: None`. Teks berisi string
//! kosong melaporkan `Some(ClipKind::Text { bytes: 0 })` (di kontrak berarti
//! "ukuran tidak diketahui"; testkit selalu tahu ukuran, jadi 0 = benar-benar 0).
//! `caps()` bawaan `{ text: true, files: true }`, dapat diubah lewat `ClipHandle`.

use super::lock;
use crate::ports::{ClipCaps, ClipContent, ClipMeta, ClipRead, ClipWriteError, ClipboardBackend};
use crate::proto::ClipKind;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

struct State {
    token: u64,
    content: ClipContent,
    sensitive: bool,
    ours: bool,
    fail_io: bool,
    caps: ClipCaps,
    writes: Vec<ClipContent>,
    peeks: u64,
    reads: u64,
}

impl State {
    fn bump(&mut self, content: ClipContent, ours: bool) -> u64 {
        self.token += 1;
        self.content = content;
        self.ours = ours;
        self.sensitive = false;
        self.token
    }
}

pub struct MemoryClipboard {
    shared: Arc<Mutex<State>>,
}

/// Pegangan bersama: baca rekaman dan simulasikan perubahan eksternal.
#[derive(Clone)]
pub struct ClipHandle {
    shared: Arc<Mutex<State>>,
}

fn kind_of(content: &ClipContent) -> Option<ClipKind> {
    Some(match content {
        ClipContent::Empty => return None,
        ClipContent::Text(t) => ClipKind::Text {
            bytes: t.len() as u32,
        },
        ClipContent::Files(f) => ClipKind::Files {
            count: f.len() as u32,
            total: f
                .iter()
                .filter_map(|p| std::fs::metadata(p).ok())
                .map(|m| m.len())
                .sum(),
        },
    })
}

fn injected() -> io::Error {
    io::Error::other("injected clipboard failure")
}

impl MemoryClipboard {
    pub fn new() -> Self {
        Self::seeded(ClipContent::Empty)
    }

    pub fn with_text(text: &str) -> Self {
        Self::seeded(ClipContent::Text(text.to_owned()))
    }

    pub fn with_files(paths: Vec<PathBuf>) -> Self {
        Self::seeded(ClipContent::Files(paths))
    }

    fn seeded(content: ClipContent) -> Self {
        Self {
            shared: Arc::new(Mutex::new(State {
                token: 1,
                content,
                sensitive: false,
                ours: false,
                fail_io: false,
                caps: ClipCaps {
                    text: true,
                    files: true,
                },
                writes: Vec::new(),
                peeks: 0,
                reads: 0,
            })),
        }
    }

    pub fn handle(&self) -> ClipHandle {
        ClipHandle {
            shared: self.shared.clone(),
        }
    }

    pub fn pair() -> (Self, ClipHandle) {
        let c = Self::new();
        let h = c.handle();
        (c, h)
    }
}

impl Default for MemoryClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardBackend for MemoryClipboard {
    fn caps(&self) -> ClipCaps {
        lock(&self.shared).caps
    }

    fn change_token(&self) -> u64 {
        lock(&self.shared).token
    }

    fn peek(&self) -> io::Result<ClipMeta> {
        let mut s = lock(&self.shared);
        if s.fail_io {
            return Err(injected());
        }
        s.peeks += 1;
        Ok(ClipMeta {
            token: s.token,
            kind: kind_of(&s.content),
            sensitive: s.sensitive,
            ours: s.ours,
        })
    }

    fn read(&self) -> io::Result<ClipRead> {
        let mut s = lock(&self.shared);
        if s.fail_io {
            return Err(injected());
        }
        s.reads += 1;
        Ok(ClipRead {
            token: s.token,
            content: s.content.clone(),
            sensitive: s.sensitive,
            ours: s.ours,
        })
    }

    fn write_text(&mut self, text: &str, expect: u64) -> Result<u64, ClipWriteError> {
        let mut s = lock(&self.shared);
        if s.fail_io {
            return Err(ClipWriteError::Io(injected()));
        }
        if s.token != expect {
            return Err(ClipWriteError::Changed);
        }
        let content = ClipContent::Text(text.to_owned());
        s.writes.push(content.clone());
        Ok(s.bump(content, true))
    }

    fn write_files(&mut self, paths: &[PathBuf], expect: u64) -> Result<u64, ClipWriteError> {
        let mut s = lock(&self.shared);
        if s.fail_io {
            return Err(ClipWriteError::Io(injected()));
        }
        if s.token != expect {
            return Err(ClipWriteError::Changed);
        }
        let content = ClipContent::Files(paths.to_vec());
        s.writes.push(content.clone());
        Ok(s.bump(content, true))
    }

    fn clear_if_token(&mut self, token: u64) -> io::Result<bool> {
        let mut s = lock(&self.shared);
        if s.fail_io {
            return Err(injected());
        }
        if s.token != token {
            return Ok(false);
        }
        s.bump(ClipContent::Empty, false);
        Ok(true)
    }
}

impl ClipHandle {
    /// Aplikasi lain menyalin teks; mengembalikan token baru.
    pub fn external_set_text(&self, text: &str) -> u64 {
        lock(&self.shared).bump(ClipContent::Text(text.to_owned()), false)
    }

    pub fn external_set_files(&self, paths: Vec<PathBuf>) -> u64 {
        lock(&self.shared).bump(ClipContent::Files(paths), false)
    }

    pub fn external_clear(&self) -> u64 {
        lock(&self.shared).bump(ClipContent::Empty, false)
    }

    /// Ubah penanda tanpa mengubah token (mis. pengelola kata sandi menandai isi).
    pub fn set_sensitive(&self, sensitive: bool) {
        lock(&self.shared).sensitive = sensitive;
    }

    pub fn set_ours(&self, ours: bool) {
        lock(&self.shared).ours = ours;
    }

    /// Semua operasi mengembalikan galat I/O sampai dimatikan.
    pub fn set_fail_io(&self, fail: bool) {
        lock(&self.shared).fail_io = fail;
    }

    /// Atur `caps()` (di adaptor nyata hanya berubah saat start).
    pub fn set_caps(&self, caps: ClipCaps) {
        lock(&self.shared).caps = caps;
    }

    pub fn token(&self) -> u64 {
        lock(&self.shared).token
    }

    pub fn content(&self) -> ClipContent {
        lock(&self.shared).content.clone()
    }

    /// Isi yang ditulis lewat backend (`write_text`/`write_files`), berurutan.
    pub fn writes(&self) -> Vec<ClipContent> {
        lock(&self.shared).writes.clone()
    }

    pub fn peek_count(&self) -> u64 {
        lock(&self.shared).peeks
    }

    pub fn read_count(&self) -> u64 {
        lock(&self.shared).reads
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_changes_and_write_requires_expect() {
        let (mut c, h) = MemoryClipboard::pair();
        let t0 = c.change_token();
        let t1 = c.write_text("halo", t0).unwrap();
        assert_ne!(t0, t1);
        assert!(matches!(
            c.write_text("lagi", t0),
            Err(ClipWriteError::Changed)
        ));
        let r = c.read().unwrap();
        assert_eq!(r.content, ClipContent::Text("halo".into()));
        assert!(r.ours && !r.sensitive);
        assert_eq!(r.token, t1);
        let t2 = h.external_set_text("luar");
        assert_eq!(t2, t1 + 1);
        assert!(matches!(
            c.write_files(&[], t1),
            Err(ClipWriteError::Changed)
        ));
        assert!(!c.read().unwrap().ours);
        assert_eq!(h.writes(), [ClipContent::Text("halo".into())]);
    }

    #[test]
    fn peek_has_no_content_and_flags_settable() {
        let mut c = MemoryClipboard::with_text("rahasia");
        let h = c.handle();
        h.set_sensitive(true);
        let m = c.peek().unwrap();
        assert_eq!(m.kind, Some(ClipKind::Text { bytes: 7 }));
        assert!(m.sensitive && !m.ours);
        assert_eq!(h.read_count(), 0);
        assert_eq!(h.peek_count(), 1);
        h.set_sensitive(false);
        h.set_ours(true);
        assert!(c.peek().unwrap().ours);
        let t = c.change_token();
        c.write_files(&[PathBuf::from("/nonexistent/a")], t)
            .unwrap();
        assert_eq!(
            c.peek().unwrap().kind,
            Some(ClipKind::Files { count: 1, total: 0 })
        );
    }

    #[test]
    fn seeds_and_clear_if_token() {
        let mut c = MemoryClipboard::with_files(vec![PathBuf::from("/x")]);
        let h = c.handle();
        assert!(matches!(h.content(), ClipContent::Files(ref f) if f.len() == 1));
        let t = c.change_token();
        assert!(!c.clear_if_token(t + 5).unwrap());
        assert_eq!(h.content(), ClipContent::Files(vec![PathBuf::from("/x")]));
        assert!(c.clear_if_token(t).unwrap());
        assert_eq!(h.content(), ClipContent::Empty);
        assert_ne!(c.change_token(), t);
        assert_eq!(c.peek().unwrap().kind, None);
    }

    #[test]
    fn caps_default_and_settable() {
        let (c, h) = MemoryClipboard::pair();
        assert_eq!(
            c.caps(),
            ClipCaps {
                text: true,
                files: true
            }
        );
        let wl = ClipCaps {
            text: true,
            files: false,
        };
        h.set_caps(wl);
        assert_eq!(c.caps(), wl);
        assert_eq!(
            ClipCaps::default(),
            ClipCaps {
                text: false,
                files: false
            }
        );
    }

    #[test]
    fn none_is_distinct_from_text_size_zero() {
        let (mut c, h) = MemoryClipboard::pair();
        assert_eq!(c.peek().unwrap().kind, None);
        let t = c.change_token();
        c.write_text("", t).unwrap();
        assert_eq!(c.peek().unwrap().kind, Some(ClipKind::Text { bytes: 0 }));
        h.external_clear();
        assert_eq!(c.peek().unwrap().kind, None);
    }

    #[test]
    fn injected_io_failure() {
        let (mut c, h) = MemoryClipboard::pair();
        h.set_fail_io(true);
        assert!(c.peek().is_err() && c.read().is_err());
        assert!(matches!(c.write_text("a", 1), Err(ClipWriteError::Io(_))));
        assert!(c.clear_if_token(1).is_err());
        h.set_fail_io(false);
        assert!(c.write_text("a", 1).is_ok());
    }
}
