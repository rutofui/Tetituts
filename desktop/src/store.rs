//! Penyimpanan konfigurasi (K-7) dan identitas (keyring per profil).
//!
//! `FileStore` = `tetituts::engine::api::Store` di atas tiga berkas JSON di direktori
//! profil: `peers.json`, `settings.json`, `layout.json` (v2). Tulis atomik (berkas
//! sementara di direktori yang sama lalu `persist`). Berkas yang tidak terbaca sebagai
//! JSON sah TIDAK menggagalkan start: dipindah ke `<nama>.corrupt` (dipertahankan untuk
//! pemulihan manual) dan dianggap belum ada, sehingga engine memakai bawaan aman K-7.
//! Entri `peers.json` yang rusak dibuang satu per satu (engine membuang yang tak sah).
//! `layout.json` v1 (`{topology,x,y}`, sesi uji lama) dipindah ke `layout.v1.bak`.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use tetituts::engine::api::{PeerRecord, Persisted, Settings, Store};
use tetituts::layout_doc::LayoutDoc;

pub const PEERS: &str = "peers.json";
pub const SETTINGS: &str = "settings.json";
pub const LAYOUT: &str = "layout.json";
pub const LAYOUT_V1_BAK: &str = "layout.v1.bak";

pub struct FileStore {
    dir: PathBuf,
}

impl FileStore {
    /// Membuat direktori profil (mode 0700 di Unix) bila belum ada.
    pub fn new(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir)?;
        Ok(FileStore { dir })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// Baca bytes; `None` bila belum ada.
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        match std::fs::read(self.path(name)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Pindahkan berkas rusak ke `<nama>.corrupt` (menimpa yang lama); galat diabaikan.
    fn quarantine(&self, name: &str) {
        let _ = std::fs::rename(self.path(name), self.path(&format!("{name}.corrupt")));
    }

    fn write<T: serde::Serialize + ?Sized>(&self, name: &str, value: &T) -> io::Result<()> {
        let body = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
        file.write_all(&body)?;
        file.as_file().sync_all()?;
        let target = self.path(name);
        #[cfg(windows)]
        {
            for attempt in 0..5 {
                match file.persist(&target) {
                    Ok(_) => return Ok(()),
                    Err(e)
                        if attempt < 4
                            && (e.error.kind() == io::ErrorKind::PermissionDenied
                                || matches!(e.error.raw_os_error(), Some(5 | 32 | 33))) =>
                    {
                        file = e.file;
                        std::thread::sleep(std::time::Duration::from_millis(25));
                    }
                    Err(e) => return Err(e.error),
                }
            }
            unreachable!()
        }
        #[cfg(not(windows))]
        {
            file.persist(&target).map_err(|e| e.error)?;
            Ok(())
        }
    }

    fn load_peers(&self) -> io::Result<Vec<PeerRecord>> {
        let Some(bytes) = self.read(PEERS)? else {
            return Ok(Vec::new());
        };
        let Ok(items) = serde_json::from_slice::<Vec<serde_json::Value>>(&bytes) else {
            self.quarantine(PEERS);
            return Ok(Vec::new());
        };
        // Entri yang tak terurai dibuang satu per satu (K30-21); sisanya tetap dipakai.
        Ok(items
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect())
    }

    fn load_settings(&self) -> io::Result<Option<Settings>> {
        let Some(bytes) = self.read(SETTINGS)? else {
            return Ok(None);
        };
        match serde_json::from_slice(&bytes) {
            Ok(s) => Ok(Some(s)),
            Err(_) => {
                self.quarantine(SETTINGS);
                Ok(None)
            }
        }
    }

    fn load_layout(&self) -> io::Result<Option<LayoutDoc>> {
        let Some(bytes) = self.read(LAYOUT)? else {
            return Ok(None);
        };
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(&bytes) {
            if map.contains_key("topology") && !map.contains_key("devices") {
                // v1: tidak dimigrasi; disimpan sebagai cadangan.
                std::fs::rename(self.path(LAYOUT), self.path(LAYOUT_V1_BAK))?;
                return Ok(None);
            }
        }
        match serde_json::from_slice(&bytes) {
            Ok(doc) => Ok(Some(doc)),
            Err(_) => {
                self.quarantine(LAYOUT);
                Ok(None)
            }
        }
    }
}

impl Store for FileStore {
    fn load(&self) -> io::Result<Persisted> {
        Ok(Persisted {
            peers: self.load_peers()?,
            layout: self.load_layout()?,
            settings: self.load_settings()?,
        })
    }

    fn save_peers(&self, peers: &[PeerRecord]) -> io::Result<()> {
        self.write(PEERS, peers)
    }

    fn save_layout(&self, layout: &LayoutDoc) -> io::Result<()> {
        self.write(LAYOUT, layout)
    }

    fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        self.write(SETTINGS, settings)
    }
}

/// Layanan keyring (tidak berubah dari sesi uji lama).
pub const KEYRING_SERVICE: &str = "local.tetituts.desktop";

/// Identitas perangkat dari keyring akun `account` (`Profile::keyring_account`);
/// dibuat dan disimpan bila belum ada. Penyimpanan terkunci/tak tersedia = galat
/// (identitas tidak boleh dibuat ulang diam-diam).
pub fn keyring_identity(account: &str) -> Result<tetituts::identity::Identity, String> {
    use tetituts::identity::Identity;
    use zeroize::Zeroizing;
    let entry = keyring::Entry::new(KEYRING_SERVICE, account).map_err(|e| e.to_string())?;
    match entry.get_secret() {
        Ok(secret) => {
            Identity::from_credential_record(&Zeroizing::new(secret)).map_err(|e| e.to_string())
        }
        Err(keyring::Error::NoEntry) => {
            let identity = Identity::generate().map_err(|e| e.to_string())?;
            entry
                .set_secret(&identity.credential_record())
                .map_err(|e| e.to_string())?;
            Ok(identity)
        }
        Err(error) => Err(format!(
            "Penyimpanan kredensial terkunci atau tidak tersedia: {error}"
        )),
    }
}

/// Folder penerimaan siap pakai (`prepare_receive_dir`): dibuat bila belum ada.
pub fn prepare_receive(dir: &Path) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    tetituts::transfer_storage::prepare_receive_dir(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetituts::engine::api::Settings;

    fn store() -> (tempfile::TempDir, FileStore) {
        let dir = tempfile::tempdir().unwrap();
        let s = FileStore::new(dir.path().join("p")).unwrap();
        (dir, s)
    }

    #[test]
    fn empty_directory_loads_nothing_so_engine_uses_k7_defaults() {
        let (_d, s) = store();
        assert_eq!(s.load().unwrap(), Persisted::default());
    }

    #[test]
    fn save_then_load_round_trips_all_three_files() {
        let (_d, s) = store();
        let settings = Settings::secure_defaults("Uji", 24900, "/tmp/r".into());
        s.save_settings(&settings).unwrap();
        s.save_peers(&[]).unwrap();
        let layout = LayoutDoc::empty();
        s.save_layout(&layout).unwrap();
        let got = s.load().unwrap();
        assert_eq!(got.settings, Some(settings));
        assert_eq!(got.layout, Some(layout));
        assert!(got.peers.is_empty());
    }

    #[test]
    fn writes_are_atomic_and_leave_no_temporary_files() {
        let (_d, s) = store();
        for port in 24900..24910 {
            let st = Settings::secure_defaults("A", port, "/tmp/r".into());
            s.save_settings(&st).unwrap();
            assert_eq!(s.load().unwrap().settings.unwrap().port, port);
        }
        let names: Vec<_> = std::fs::read_dir(&s.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec![SETTINGS.to_string()], "{names:?}");
    }

    #[test]
    fn layout_v1_is_renamed_to_bak_and_treated_as_absent() {
        let (_d, s) = store();
        std::fs::write(
            s.path(LAYOUT),
            br#"{"topology":"[(0,0,1,1)]","x":80,"y":70}"#,
        )
        .unwrap();
        assert_eq!(s.load().unwrap().layout, None);
        assert!(!s.path(LAYOUT).exists());
        assert!(s.path(LAYOUT_V1_BAK).exists());
        // Muat ulang tidak gagal; simpan v2 baru tidak menyentuh cadangan.
        s.save_layout(&LayoutDoc::empty()).unwrap();
        assert!(s.load().unwrap().layout.is_some());
        assert!(s.path(LAYOUT_V1_BAK).exists());
    }

    #[test]
    fn corrupt_files_do_not_fail_start_and_are_kept_aside() {
        let (_d, s) = store();
        for name in [PEERS, SETTINGS, LAYOUT] {
            std::fs::write(s.path(name), b"{ bukan json").unwrap();
        }
        assert_eq!(s.load().unwrap(), Persisted::default());
        for name in [PEERS, SETTINGS, LAYOUT] {
            assert!(!s.path(name).exists(), "{name}");
            assert!(s.path(&format!("{name}.corrupt")).exists(), "{name}");
        }
    }

    #[test]
    fn unsupported_layout_version_is_set_aside_not_fatal() {
        let (_d, s) = store();
        std::fs::write(s.path(LAYOUT), br#"{"version":3,"devices":[]}"#).unwrap();
        assert_eq!(s.load().unwrap().layout, None);
        assert!(s.path("layout.json.corrupt").exists());
    }

    #[test]
    fn bad_peer_entries_are_dropped_one_by_one() {
        let (_d, s) = store();
        std::fs::write(s.path(PEERS), br#"[{"bukan":"peer"}, 7]"#).unwrap();
        assert!(s.load().unwrap().peers.is_empty());
        assert!(s.path(PEERS).exists(), "daftar sah disimpan apa adanya");
    }

    #[cfg(unix)]
    #[test]
    fn profile_directory_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, s) = store();
        let mode = std::fs::metadata(&s.dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn prepare_receive_creates_and_returns_usable_directory() {
        let d = tempfile::tempdir().unwrap();
        let p = prepare_receive(&d.path().join("in")).unwrap();
        assert!(p.is_dir());
    }
}
