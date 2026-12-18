//! Private clipboard file cache. The caller provides the clock for expiry and eviction.

use super::ensure_private_dir;
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Masa tenggang minimum setelah referensi clipboard dilepas.
pub const CACHE_GRACE: Duration = Duration::from_secs(600);
/// Usia maksimum mutlak entri cache (juga untuk entri yang masih dirujuk).
pub const CACHE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

struct CacheEntry {
    path: PathBuf,
    bytes: u64,
    created: Instant,
    released: Option<Instant>,
}

/// Cache privat untuk copy/paste file, berkuota. Aturan:
/// - `open` menyiapkan direktori privat dan menghapus sisa isi proses sebelumnya.
///   Linux dan macOS memakai mode 0700. Di Windows, direktori baru dibuat dengan
///   DACL privat.
/// - `reserve(key, bytes, now)` membuat subdirektori privat bernama hex `key`
///   dan menghitung `bytes` terhadap kuota. Kunci ganda: `AlreadyExists`. Bila total
///   melebihi kuota, dijalankan penggusuran (entri lepas yang masa tenggangnya
///   lewat, tertua dulu, dan batas usia mutlak); bila tetap melebihi: galat
///   `QuotaExceeded` "cache quota exceeded". Jalur hasilnya dipakai sebagai
///   `destination` `Receiver::begin`.
/// - `release(key, now)`: referensi clipboard dilepas; entri boleh dihapus paling
///   cepat `now + CACHE_GRACE` (rilis berulang tidak memundurkan/memajukan tenggat
///   pertama). `retain(key)` membatalkan pelepasan.
/// - `revoke(key)`: hapus segera apa pun statusnya (pencabutan izin).
/// - `sweep(now)`: (1) entri APA PUN, termasuk yang masih dirujuk, dengan usia
///   (sejak `reserve`) lebih dari `CACHE_MAX_AGE` dihapus (batas mutlak); (2) bila
///   total melebihi kuota, entri lepas yang tenggangnya lewat (`now >= released +
///   CACHE_GRACE`) dihapus tertua dulu sampai total <= kuota. Entri lepas tidak
///   pernah dihapus sebelum tenggangnya lewat kecuali oleh `revoke`, dan entri yang
///   masih dirujuk tidak pernah digusur karena kuota.
/// - Pemakaian (`usage`) = jumlah `bytes` yang dipesan.
///
/// Tersedia di Linux, macOS, dan Windows. Di platform lain `open` mengembalikan `Unsupported`.
pub struct Cache {
    dir: PathBuf,
    quota: u64,
    entries: HashMap<[u8; 16], CacheEntry>,
}

impl Cache {
    pub fn open(dir: &Path, quota_bytes: u64) -> io::Result<Cache> {
        if let Some(parent) = dir.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        ensure_private_dir(dir)?;
        let dir = dir.canonicalize()?;
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                std::fs::remove_dir_all(path)?;
            } else {
                let removed = std::fs::remove_file(&path);
                // Di Windows, tautan direktori/junction melaporkan is_dir() == false tetapi harus dihapus dengan remove_dir.
                #[cfg(windows)]
                let removed = removed.or_else(|e| std::fs::remove_dir(&path).map_err(|_| e));
                removed?;
            }
        }
        Ok(Cache {
            dir,
            quota: quota_bytes,
            entries: HashMap::new(),
        })
    }

    pub fn reserve(&mut self, key: [u8; 16], bytes: u64, now: Instant) -> io::Result<PathBuf> {
        if self.entries.contains_key(&key) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "cache key already reserved",
            ));
        }
        let exceeded = || io::Error::new(io::ErrorKind::QuotaExceeded, "cache quota exceeded");
        if bytes > self.quota {
            return Err(exceeded());
        }
        if self.exceeds_quota(bytes) {
            let evict_err = self.evict(now, bytes).err();
            if self.exceeds_quota(bytes) {
                return Err(evict_err.unwrap_or_else(exceeded));
            }
        }
        let path = self.dir.join(format!("{:032x}", u128::from_be_bytes(key)));
        ensure_private_dir(&path)?;
        self.entries.insert(
            key,
            CacheEntry {
                path: path.clone(),
                bytes,
                created: now,
                released: None,
            },
        );
        Ok(path)
    }

    pub fn release(&mut self, key: [u8; 16], now: Instant) {
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.released.get_or_insert(now);
        }
    }

    pub fn retain(&mut self, key: [u8; 16]) {
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.released = None;
        }
    }

    pub fn revoke(&mut self, key: [u8; 16]) -> io::Result<()> {
        self.remove(key)
    }

    pub fn sweep(&mut self, now: Instant) -> io::Result<()> {
        self.evict(now, 0)
    }

    pub fn usage(&self) -> u64 {
        self.entries.values().map(|entry| entry.bytes).sum()
    }

    pub fn path(&self, key: [u8; 16]) -> Option<PathBuf> {
        self.entries.get(&key).map(|entry| entry.path.clone())
    }

    pub fn contains(&self, key: [u8; 16]) -> bool {
        self.entries.contains_key(&key)
    }

    fn exceeds_quota(&self, extra: u64) -> bool {
        self.usage().saturating_add(extra) > self.quota
    }

    fn remove(&mut self, key: [u8; 16]) -> io::Result<()> {
        let Some(entry) = self.entries.get(&key) else {
            return Ok(());
        };
        match std::fs::remove_dir_all(&entry.path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        self.entries.remove(&key);
        Ok(())
    }

    /// Hapus entri melewati batas usia, lalu gusur entri lepas (tenggang lewat,
    /// tertua dulu) sampai `usage + extra <= quota`. Galat pertama dikembalikan
    /// setelah semua kandidat dicoba.
    fn evict(&mut self, now: Instant, extra: u64) -> io::Result<()> {
        let mut first_error = None;
        let mut note = |result: io::Result<()>| {
            if let Err(error) = result {
                first_error.get_or_insert(error);
            }
        };
        let expired: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| now.saturating_duration_since(entry.created) > CACHE_MAX_AGE)
            .map(|(&key, _)| key)
            .collect();
        for key in expired {
            note(self.remove(key));
        }
        if self.exceeds_quota(extra) {
            let mut candidates: Vec<_> = self
                .entries
                .iter()
                .filter(|(_, entry)| {
                    entry
                        .released
                        .is_some_and(|at| now.saturating_duration_since(at) >= CACHE_GRACE)
                })
                .map(|(&key, entry)| (entry.created, key))
                .collect();
            candidates.sort();
            for (_, key) in candidates {
                if !self.exceeds_quota(extra) {
                    break;
                }
                note(self.remove(key));
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}
