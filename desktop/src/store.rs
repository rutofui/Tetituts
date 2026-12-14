//! Penyimpanan konfigurasi dan identitas (keyring per profil).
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
const PAIRING_UNDO: &str = "pairing-undo-v1.json";
const PAIRING_COMMITTED: &str = "pairing-committed-v1.json";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PairingUndo {
    peers: PriorFile,
    settings: PriorFile,
}

#[derive(serde::Serialize, serde::Deserialize)]
enum PriorFile {
    Missing,
    Json(String),
}

pub struct FileStore {
    dir: PathBuf,
}

impl FileStore {
    /// Membuat direktori profil (mode 0700 di Unix) bila belum ada.
    pub fn new(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        crate::profile::private_directory(&dir)?;
        let store = FileStore { dir };
        store.recover_pairing()?;
        Ok(store)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn remove_if_present(&self, name: &str) -> io::Result<()> {
        match std::fs::remove_file(self.path(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    fn sync_dir(&self) -> io::Result<()> {
        #[cfg(unix)]
        std::fs::File::open(&self.dir)?.sync_all()?;
        Ok(())
    }

    fn move_marker(&self, from: &str, to: &str) -> io::Result<()> {
        #[cfg(windows)]
        return tetituts::transfer_storage::move_durable(&self.path(from), &self.path(to), false);
        #[cfg(not(windows))]
        std::fs::rename(self.path(from), self.path(to))
    }

    fn finish_pairing(&self) -> io::Result<()> {
        self.move_marker(PAIRING_UNDO, PAIRING_COMMITTED)?;
        if let Err(error) = self.sync_dir() {
            self.move_marker(PAIRING_COMMITTED, PAIRING_UNDO)?;
            return Err(error);
        }
        // A remaining committed marker is harmless. The next open cleans it up.
        let _ = self.remove_if_present(PAIRING_COMMITTED);
        Ok(())
    }

    fn recover_pairing(&self) -> io::Result<()> {
        self.remove_if_present(PAIRING_COMMITTED)?;
        let Some(bytes) = self.read(PAIRING_UNDO)? else {
            return Ok(());
        };
        let prior: PairingUndo = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        if let PriorFile::Json(body) = &prior.peers {
            serde_json::from_str::<Vec<serde_json::Value>>(body).map_err(io::Error::other)?;
        }
        if let PriorFile::Json(body) = &prior.settings {
            serde_json::from_str::<Settings>(body).map_err(io::Error::other)?;
        }
        for (name, file) in [(PEERS, prior.peers), (SETTINGS, prior.settings)] {
            match file {
                PriorFile::Json(contents) => self.write_bytes(name, contents.as_bytes())?,
                PriorFile::Missing => self.remove_if_present(name)?,
            }
        }
        self.sync_dir()?;
        self.finish_pairing()
    }

    fn commit_pairing(
        &self,
        peers: &[PeerRecord],
        write_settings: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        self.recover_pairing()?;
        let before = |name| match self.read(name)? {
            None => Ok(PriorFile::Missing),
            Some(bytes) => String::from_utf8(bytes)
                .map(PriorFile::Json)
                .map_err(io::Error::other),
        };
        let prior = PairingUndo {
            peers: before(PEERS)?,
            settings: before(SETTINGS)?,
        };
        self.write(PAIRING_UNDO, &prior)?;
        self.sync_dir()?;
        let commit = self
            .write(PEERS, peers)
            .and_then(|()| write_settings())
            .and_then(|()| self.sync_dir())
            .and_then(|()| self.finish_pairing());
        if let Err(e) = commit {
            if self.read(PAIRING_UNDO)?.is_none() {
                self.write(PAIRING_UNDO, &prior)?;
                self.sync_dir()?;
            }
            self.recover_pairing()?;
            return Err(e);
        }
        Ok(())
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
        self.write_bytes(name, &body)
    }

    fn write_bytes(&self, name: &str, body: &[u8]) -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
        file.write_all(body)?;
        file.as_file().sync_all()?;
        let target = self.path(name);
        #[cfg(windows)]
        {
            for attempt in 0..5 {
                match tetituts::transfer_storage::move_durable(file.path(), &target, true) {
                    Ok(()) => return Ok(()),
                    Err(e)
                        if attempt < 4
                            && (e.kind() == io::ErrorKind::PermissionDenied
                                || matches!(e.raw_os_error(), Some(5 | 32 | 33))) =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(25));
                    }
                    Err(e) => return Err(e),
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

    fn load_layout(&self) -> io::Result<(Option<LayoutDoc>, Vec<LayoutDoc>)> {
        let Some(bytes) = self.read(LAYOUT)? else {
            return Ok((None, Vec::new()));
        };
        let Ok(mut root) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            self.quarantine(LAYOUT);
            return Ok((None, Vec::new()));
        };
        if root.get("topology").is_some() && root.get("devices").is_none() {
            std::fs::rename(self.path(LAYOUT), self.path(LAYOUT_V1_BAK))?;
            return Ok((None, Vec::new()));
        }
        // One malformed history entry must not hide the active v2 document.
        let history = root
            .get_mut("adaptive_profiles")
            .map(serde_json::Value::take);
        match serde_json::from_value::<LayoutDoc>(root) {
            Ok(mut doc) => {
                let profiles: Vec<LayoutDoc> = match history {
                    Some(serde_json::Value::Array(items)) => items
                        .into_iter()
                        .rev()
                        .take(tetituts::engine::api::MAX_LAYOUT_PROFILES)
                        .rev()
                        .filter_map(|value| serde_json::from_value(value).ok())
                        .collect(),
                    _ => Vec::new(),
                };
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                if doc.needs_sync_recovery(now) {
                    self.write_bytes("layout.before-recovery.json", &bytes)?;
                    doc.sync = None;
                    self.save_layout_state(&doc, &profiles)?;
                }
                Ok((Some(doc), profiles))
            }
            Err(_) => {
                self.quarantine(LAYOUT);
                Ok((None, Vec::new()))
            }
        }
    }
}

impl Store for FileStore {
    fn save_pairing(&self, peers: &[PeerRecord], settings: &Settings) -> io::Result<()> {
        self.commit_pairing(peers, || self.write(SETTINGS, settings))
    }

    fn load(&self) -> io::Result<Persisted> {
        self.recover_pairing()?;
        let (layout, layout_profiles) = self.load_layout()?;
        Ok(Persisted {
            peers: self.load_peers()?,
            layout,
            layout_profiles,
            settings: self.load_settings()?,
        })
    }

    fn save_peers(&self, peers: &[PeerRecord]) -> io::Result<()> {
        self.recover_pairing()?;
        self.write(PEERS, peers)
    }

    fn save_layout(&self, layout: &LayoutDoc) -> io::Result<()> {
        self.save_layout_state(layout, &[])
    }

    fn save_layout_state(&self, layout: &LayoutDoc, profiles: &[LayoutDoc]) -> io::Result<()> {
        #[derive(serde::Serialize)]
        struct LayoutFile<'a> {
            #[serde(flatten)]
            active: &'a LayoutDoc,
            #[serde(skip_serializing_if = "<[LayoutDoc]>::is_empty")]
            adaptive_profiles: &'a [LayoutDoc],
        }
        self.write(
            LAYOUT,
            &LayoutFile {
                active: layout,
                adaptive_profiles: profiles,
            },
        )
    }

    fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        self.recover_pairing()?;
        self.write(SETTINGS, settings)
    }
}

/// Layanan keyring (tidak berubah dari sesi uji lama).
pub const KEYRING_SERVICE: &str = "local.tetituts.desktop";

/// Identitas perangkat dari keyring akun `account` (`Profile::keyring_account`);
/// dibuat dan disimpan bila belum ada. Penyimpanan terkunci/tak tersedia = galat
/// (identitas tidak boleh dibuat ulang diam-diam).
pub fn keyring_identity(
    account: &str,
    store: &FileStore,
) -> Result<tetituts::identity::Identity, String> {
    use tetituts::identity::Identity;
    use zeroize::Zeroizing;
    let entry = keyring::Entry::new(KEYRING_SERVICE, account).map_err(|e| e.to_string())?;
    match entry.get_secret() {
        Ok(secret) => {
            Identity::from_credential_record(&Zeroizing::new(secret)).map_err(|e| e.to_string())
        }
        Err(keyring::Error::NoEntry) => {
            if let Some(bytes) = store.read(PEERS).map_err(|e| e.to_string())? {
                if !serde_json::from_slice::<Vec<serde_json::Value>>(&bytes)
                    .is_ok_and(|v| v.is_empty())
                {
                    return Err("Device identity is missing. Restore the credential for this profile or create a new profile and pair again. Existing pairings have been preserved.".into());
                }
            }
            let identity = Identity::generate().map_err(|e| e.to_string())?;
            entry
                .set_secret(&identity.credential_record())
                .map_err(|e| e.to_string())?;
            Ok(identity)
        }
        Err(error) => Err(format!(
            "The credential store is locked or unavailable: {error}"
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
    fn pairing_recovers_old_files_after_process_death_before_commit() {
        const CHILD_DIR: &str = "TETITUTS_TEST_UNCOMMITTED_PAIR";
        if let Some(path) = std::env::var_os(CHILD_DIR) {
            let s = FileStore::new(path).unwrap();
            let settings = Settings::secure_defaults("old", 24832, "/tmp/r".into());
            s.save_settings(&settings).unwrap();
            let mut changed = settings;
            changed.controller = true;
            s.commit_pairing(&[], || {
                s.write(SETTINGS, &changed)?;
                std::process::exit(42); // No destructors, no normal engine shutdown.
            })
            .unwrap();
            unreachable!();
        }
        let (dir, s) = store();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "store::tests::pairing_recovers_old_files_after_process_death_before_commit",
                "--test-threads=1",
            ])
            .env(CHILD_DIR, &s.dir)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(42));
        // First recovery cannot restore the file. The next attempt must use the same undo.
        let obstruction = s.path(SETTINGS);
        std::fs::remove_file(&obstruction).unwrap();
        std::fs::create_dir(&obstruction).unwrap();
        assert!(s.load().is_err());
        assert!(s.path(PAIRING_UNDO).exists());
        assert!(s.save_peers(&[]).is_err());
        std::fs::remove_dir(obstruction).unwrap();
        let recovered = FileStore::new(dir.path().join("p"))
            .unwrap()
            .load()
            .unwrap();
        assert!(!recovered.settings.unwrap().controller);
        assert!(!s.path(PEERS).exists());
        assert!(!s.path(PAIRING_UNDO).exists());
        let mut updated = Settings::secure_defaults("new", 24833, "/tmp/r".into());
        updated.controller = true;
        s.commit_pairing(&[], || s.write(SETTINGS, &updated))
            .unwrap();
        assert_eq!(s.load().unwrap().settings, Some(updated));
    }

    #[test]
    fn pairing_write_and_compensation_failure_leave_durable_undo() {
        let (_d, s) = store();
        let settings = Settings::secure_defaults("original", 24832, "/tmp/r".into());
        s.save_settings(&settings).unwrap();
        let result = s.commit_pairing(&[], || {
            std::fs::remove_file(s.path(SETTINGS))?;
            std::fs::create_dir(s.path(SETTINGS))?;
            Err(io::Error::other("settings volume unavailable"))
        });
        assert!(result.is_err());
        assert!(FileStore::new(&s.dir).is_err());
        assert!(s.path(PAIRING_UNDO).exists());
        std::fs::remove_dir(s.path(SETTINGS)).unwrap();
        let reopened = FileStore::new(&s.dir).unwrap();
        assert_eq!(reopened.load().unwrap().settings, Some(settings));
        assert!(!s.path(PEERS).exists());
    }

    #[test]
    fn committed_marker_left_after_restart_preserves_new_peer_decision() {
        let (_d, s) = store();
        let original = Settings::secure_defaults("before", 24832, "/tmp/r".into());
        s.save_settings(&original).unwrap();
        let mut settings = original.clone();
        settings.controller = true;
        let identity = tetituts::identity::Identity::generate().unwrap();
        let prior_peer = tetituts::trust::TrustedPeer::new(
            identity.certificate().clone(),
            "test peer",
            Default::default(),
        )
        .unwrap()
        .to_record();
        s.save_peers(std::slice::from_ref(&prior_peer)).unwrap();
        let mut peer = prior_peer.clone();
        peer.perms.files_send = true;
        s.save_pairing(std::slice::from_ref(&peer), &settings)
            .unwrap();
        // Simulate a cleanup unlink which did not persist. The durable rename
        // marks these old values as obsolete, even though the marker survived.
        s.write(
            PAIRING_COMMITTED,
            &PairingUndo {
                peers: PriorFile::Json(serde_json::to_string(&[prior_peer]).unwrap()),
                settings: PriorFile::Json(serde_json::to_string(&original).unwrap()),
            },
        )
        .unwrap();
        let reopened = FileStore::new(&s.dir).unwrap();
        let state = reopened.load().unwrap();
        assert_eq!(state.settings, Some(settings));
        assert_eq!(state.peers, vec![peer]);
        assert!(!reopened.path(PAIRING_COMMITTED).exists());
    }

    #[test]
    fn incomplete_undo_fails_closed_without_touching_trust() {
        let (_dir, s) = store();
        s.write(PEERS, &vec!["prior"]).unwrap();
        std::fs::write(s.path(PAIRING_UNDO), b"{}").unwrap();
        let original = s.read(PEERS).unwrap();
        assert!(s.load().is_err());
        assert!(s.save_peers(&[]).is_err());
        assert_eq!(s.read(PEERS).unwrap(), original);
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
    fn display_history_is_atomic_profile_local_and_tolerates_a_bad_snapshot() {
        use tetituts::layout_doc::{DeviceRef, LayoutDevice, LayoutMonitor};
        let (dir, s) = store();
        let single = |id: &str| LayoutDoc {
            devices: vec![LayoutDevice {
                device: DeviceRef::SelfDevice,
                x: 20,
                y: 30,
                monitors: vec![LayoutMonitor {
                    id: id.to_owned(),
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1080,
                }],
            }],
            ..LayoutDoc::empty()
        };
        let laptop = single("internal");
        let external = single("dock");
        s.save_layout(&laptop).unwrap();
        assert!(s.load().unwrap().layout_profiles.is_empty());
        let saved = [laptop, external.clone()];
        s.save_layout_state(&external, &saved).unwrap();
        let bytes = s.read(LAYOUT).unwrap().unwrap();
        // Unmodified v2 readers still see the active arrangement.
        assert_eq!(
            serde_json::from_slice::<LayoutDoc>(&bytes).unwrap(),
            external
        );
        let mut json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        json["adaptive_profiles"]
            .as_array_mut()
            .unwrap()
            .insert(1, serde_json::json!({"version":99}));
        s.write(LAYOUT, &json).unwrap();
        let loaded = FileStore::new(&s.dir).unwrap().load().unwrap();
        assert_eq!(loaded.layout, Some(external));
        assert_eq!(loaded.layout_profiles, saved);
        let other = FileStore::new(dir.path().join("other")).unwrap();
        assert_eq!(other.load().unwrap(), Persisted::default());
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
    fn invalid_sync_rank_is_backed_up_before_recovery() {
        let (_d, s) = store();
        let mut doc = LayoutDoc::empty();
        doc.sync = Some(tetituts::layout_doc::LayoutSyncMeta {
            revision: u64::MAX,
            updated_at_ms: u64::MAX,
            origin: [1; 32],
            auto: false,
        });
        s.save_layout(&doc).unwrap();
        let original = s.read(LAYOUT).unwrap().unwrap();
        assert!(s.load().unwrap().layout.unwrap().sync.is_none());
        assert_eq!(
            s.read("layout.before-recovery.json").unwrap().unwrap(),
            original
        );
        assert!(s.load().unwrap().layout.unwrap().sync.is_none());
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
