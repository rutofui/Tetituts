//! Profile files and device credentials. A damaged profile can start with
//! usable entries after the original bytes are saved beside it. Never replace
//! an earlier recovery copy or continue a repair that could not be saved.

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

#[derive(Default)]
pub struct StartupProfile {
    pub settings: Option<Settings>,
    pub notices: Vec<(&'static str, String)>,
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

    /// Preserve distinct originals, including a partially usable file that
    /// may be rewritten by a later save. Repeated reads reuse the same copy.
    fn backup(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let mut number = 0_usize;
        loop {
            let path = if number == 0 {
                self.path(name)
            } else {
                self.path(&format!("{name}.{number}"))
            };
            match std::fs::symlink_metadata(&path) {
                Ok(info) => {
                    if info.is_file()
                        && info.len() == bytes.len() as u64
                        && std::fs::read(&path)? == bytes
                    {
                        return Ok(());
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    let mut copy = tempfile::NamedTempFile::new_in(&self.dir)?;
                    copy.write_all(bytes)?;
                    copy.as_file().sync_all()?;
                    match copy.persist_noclobber(&path) {
                        Ok(_) => return self.sync_dir(),
                        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(e) => return Err(e.error),
                    }
                }
                Err(e) => return Err(e),
            }
            number += 1;
        }
    }

    fn set_aside(&self, name: &str, backup: &str, bytes: &[u8]) -> io::Result<()> {
        self.backup(backup, bytes)?;
        // A concurrent manual repair must not be discarded.
        if std::fs::read(self.path(name))? != bytes {
            return Err(io::Error::other(
                "The profile changed during recovery. Reopen Tetituts to reload it.",
            ));
        }
        self.remove_if_present(name)?;
        self.sync_dir()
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

    fn load_peers(&self, startup: &mut StartupProfile) -> io::Result<Vec<PeerRecord>> {
        let Some(bytes) = self.read(PEERS)? else {
            return Ok(Vec::new());
        };
        let Ok(items) = serde_json::from_slice::<Vec<serde_json::Value>>(&bytes) else {
            self.set_aside(PEERS, "peers.json.corrupt", &bytes)?;
            startup.notices.push(("profile_devices",
                "The list of computers could not be read. Tetituts saved a backup in this profile. Review Devices before pairing again.".into()));
            return Ok(Vec::new());
        };
        let total = items.len();
        let peers: Vec<_> = items
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect();
        if total != peers.len() {
            self.backup("peers.json.corrupt", &bytes)?;
            startup.notices.push(("profile_devices",
                "Some saved computers could not be loaded. Tetituts kept the original list in this profile. Check which computers are still paired.".into()));
        }
        Ok(peers)
    }

    fn load_settings(&self) -> io::Result<Option<Settings>> {
        let Some(bytes) = self.read(SETTINGS)? else {
            return Ok(None);
        };
        match serde_json::from_slice(&bytes) {
            Ok(s) => Ok(Some(s)),
            Err(_) => {
                self.set_aside(SETTINGS, "settings.json.corrupt", &bytes)?;
                Ok(None)
            }
        }
    }

    fn load_layout(
        &self,
        startup: &mut StartupProfile,
    ) -> io::Result<(Option<LayoutDoc>, Vec<LayoutDoc>)> {
        let Some(bytes) = self.read(LAYOUT)? else {
            return Ok((None, Vec::new()));
        };
        let invalid = |startup: &mut StartupProfile| {
            self.set_aside(LAYOUT, "layout.json.corrupt", &bytes)?;
            startup.notices.push(("profile_layout",
                "Tetituts saved a backup of the unreadable layout. Check the new screen positions before switching computers.".into()));
            Ok((None, Vec::new()))
        };
        let Ok(mut root) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return invalid(startup);
        };
        if root.get("topology").is_some() && root.get("devices").is_none() {
            self.set_aside(LAYOUT, LAYOUT_V1_BAK, &bytes)?;
            startup.notices.push(("profile_layout",
                "Tetituts kept a copy of the older screen layout. Review the current arrangement before switching computers.".into()));
            return Ok((None, Vec::new()));
        }
        // One malformed history entry must not hide the active v2 document.
        let history = root
            .get_mut("adaptive_profiles")
            .map(serde_json::Value::take);
        match serde_json::from_value::<LayoutDoc>(root) {
            Ok(mut doc) => {
                let expected = match &history {
                    None => 0,
                    Some(serde_json::Value::Array(items)) => {
                        items.len().min(tetituts::engine::api::MAX_LAYOUT_PROFILES)
                    }
                    Some(_) => 1,
                };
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
                let reset = doc.needs_sync_recovery(now);
                if reset || profiles.len() != expected {
                    self.backup("layout.before-recovery.json", &bytes)?;
                    if reset {
                        doc.sync = None;
                    }
                    self.save_layout_state(&doc, &profiles)?;
                    startup.notices.push(("profile_layout",
                        "The current display layout was recovered. Tetituts backed up the original. Check your saved screen positions.".into()));
                }
                Ok((Some(doc), profiles))
            }
            Err(_) => invalid(startup),
        }
    }

    fn read_profile(&self, startup: &mut StartupProfile) -> io::Result<Persisted> {
        self.recover_pairing()?;
        let (layout, layout_profiles) = self.load_layout(startup)?;
        Ok(Persisted {
            peers: self.load_peers(startup)?,
            layout,
            layout_profiles,
            settings: self.load_settings()?,
        })
    }

    /// Apply safe recovery settings before initializing OS adapters or
    /// connecting to peers. A restart must not silently resume sharing.
    pub fn prepare_startup(&self, port: u16) -> io::Result<StartupProfile> {
        let mut startup = StartupProfile::default();
        startup.settings = self.read_profile(&mut startup)?.settings;
        if startup.settings.is_none() && self.path("settings.json.corrupt").try_exists()? {
            let recovered = Settings {
                listening: false,
                clipboard_paused: true,
                diagnostics: false,
                port,
                ..Settings::default()
            };
            self.save_settings(&recovered)?;
            self.sync_dir()?;
            startup.settings = Some(recovered);
            startup.notices.push(("profile_settings",
                "Tetituts backed up unreadable settings. Clipboard sharing is paused. Incoming connections and diagnostics are off. Review Settings before reconnecting.".into()));
        }
        Ok(startup)
    }
}

impl Store for FileStore {
    fn save_pairing(&self, peers: &[PeerRecord], settings: &Settings) -> io::Result<()> {
        self.commit_pairing(peers, || self.write(SETTINGS, settings))
    }

    fn load(&self) -> io::Result<Persisted> {
        self.read_profile(&mut StartupProfile::default())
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

#[cfg(target_os = "linux")]
fn secret_service_timed_out(error: &keyring::Error) -> bool {
    let keyring::Error::PlatformFailure(service) = error else {
        return false;
    };
    let Some(dbus_secret_service::Error::Dbus(bus)) = service.downcast_ref() else {
        return false;
    };
    matches!(
        bus.name(),
        Some(
            "org.freedesktop.DBus.Error.NoReply"
                | "org.freedesktop.DBus.Error.Timeout"
                | "org.freedesktop.DBus.Error.TimedOut"
        )
    )
}

// At sign-in a Secret Service session can time out before returning an
// existing entry. A fresh read may recover it, including after a lost
// acknowledgement of the first write. Never repeat a write, a denial or
// a missing-entry lookup.
fn read_credential(
    mut read: impl FnMut() -> Result<Vec<u8>, keyring::Error>,
) -> Result<zeroize::Zeroizing<Vec<u8>>, keyring::Error> {
    let value = read();
    #[cfg(target_os = "linux")]
    let value = if value.as_ref().is_err_and(secret_service_timed_out) {
        read()
    } else {
        value
    };
    value.map(zeroize::Zeroizing::new)
}

fn save_credential(entry: &keyring::Entry, record: &[u8]) -> Result<(), String> {
    match entry.set_secret(record) {
        Ok(()) => Ok(()),
        #[cfg(target_os = "linux")]
        Err(error) if secret_service_timed_out(&error) => {
            // A missing reply doesn't tell us whether the write committed.
            // Never issue a second write or run with an unconfirmed identity.
            let saved = read_credential(|| entry.get_secret());
            if saved.is_ok_and(|bytes| bytes.as_slice() == record) {
                Ok(())
            } else {
                Err("Tetituts could not confirm that your login keyring saved this computer’s identity. Check that Secret Service is available, then reopen Tetituts.".into())
            }
        }
        Err(error) => Err(credential_error(error)),
    }
}

fn credential_error(error: keyring::Error) -> String {
    #[cfg(target_os = "linux")]
    if secret_service_timed_out(&error) {
        return "Secret Service didn’t respond. Check that your login keyring is available, then reopen Tetituts. Your pairings are unchanged.".into();
    }
    let help = if cfg!(target_os = "linux") {
        "Unlock your login keyring and check that a Secret Service provider is running in this desktop session."
    } else if cfg!(target_os = "macos") {
        "Unlock your login Keychain and allow Tetituts to access its saved credential."
    } else {
        "Check that Windows Credential Manager is available for this account."
    };
    format!("The credential store is locked or unavailable. {help} Reopen Tetituts to try again.\n\n{error}")
}

/// The OS credential must use the same namespace as the configuration
/// directory. A test bundle can use the same profile name as a regular one.
pub fn keyring_identity(
    bundle_id: &str,
    account: &str,
    store: &FileStore,
) -> Result<tetituts::identity::Identity, String> {
    let entry = keyring::Entry::new(bundle_id, account).map_err(credential_error)?;
    load_identity(&entry, bundle_id, store)
}

fn load_identity(
    entry: &keyring::Entry,
    bundle_id: &str,
    store: &FileStore,
) -> Result<tetituts::identity::Identity, String> {
    use tetituts::identity::Identity;
    match read_credential(|| entry.get_secret()) {
        Ok(secret) => {
            Identity::from_credential_record(&secret).map_err(|_| {
                "Tetituts could not read this computer’s saved identity. Restore the credential for this profile or use a new profile and pair again. The saved credential and pairings are unchanged.".to_owned()
            })
        }
        Err(keyring::Error::NoEntry) => {
            // Never borrow a different app's credential or silently assign a
            // new identity to a profile that still has a trusted-device list.
            let paired = store.read(PEERS).map_err(|e| e.to_string())?.is_some_and(|bytes| {
                !serde_json::from_slice::<Vec<serde_json::Value>>(&bytes).is_ok_and(|v| v.is_empty())
            });
            if paired || store.path("peers.json.corrupt").try_exists().map_err(|e| e.to_string())? {
                return Err(if bundle_id == crate::QA_ID {
                    "This test build needs a separate identity. Restore this test profile’s credential. If you used an older test build, launch with --profile newtest and pair again. Existing pairings have been preserved.".into()
                } else {
                    "This computer’s identity is missing. Restore the credential for this profile or create a new profile and pair again. Existing pairings have been preserved.".into()
                });
            }
            let identity = Identity::generate().map_err(|e| e.to_string())?;
            save_credential(entry, &identity.credential_record())?;
            Ok(identity)
        }
        Err(error) => Err(credential_error(error)),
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

    fn credential() -> keyring::Entry {
        keyring::Entry::new_with_credential(Box::new(keyring::mock::MockCredential::default()))
    }

    #[test]
    fn credential_reopens_and_invalid_entries_are_never_replaced() {
        let (_d, store) = store();
        let entry = credential();
        let service = "local.tetituts.desktop";
        let first = load_identity(&entry, service, &store).unwrap();
        assert_eq!(
            load_identity(&entry, service, &store)
                .unwrap()
                .fingerprint(),
            first.fingerprint()
        );
        entry.set_secret(b"invalid record").unwrap();
        assert!(load_identity(&entry, service, &store).is_err());
        assert_eq!(entry.get_secret().unwrap(), b"invalid record");
    }

    #[cfg(target_os = "linux")]
    fn bus_error(name: &str) -> keyring::Error {
        keyring::secret_service::decode_error(dbus_secret_service::Error::Dbus(
            dbus::Error::new_custom(name, "test service"),
        ))
    }

    #[cfg(target_os = "linux")]
    fn fail_once(entry: &keyring::Entry, error: keyring::Error) {
        let mock: &keyring::mock::MockCredential = entry.get_credential().downcast_ref().unwrap();
        mock.set_error(error);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_slow_secret_service_can_recover_the_paired_identity() {
        let (_dir, store) = store();
        let entry = credential();
        let service = "local.tetituts.desktop";
        let original = load_identity(&entry, service, &store).unwrap();
        std::fs::write(store.path(PEERS), "[{}]").unwrap();

        for name in [
            "org.freedesktop.DBus.Error.NoReply",
            "org.freedesktop.DBus.Error.Timeout",
            "org.freedesktop.DBus.Error.TimedOut",
        ] {
            fail_once(&entry, bus_error(name));
            let restored = load_identity(&entry, service, &store).unwrap();
            assert_eq!(restored.fingerprint(), original.fingerprint());
        }
        assert_eq!(std::fs::read_to_string(store.path(PEERS)).unwrap(), "[{}]");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn secret_service_recovery_respects_denial_and_missing_credentials() {
        let (_dir, store) = store();
        let entry = credential();
        let service = "local.tetituts.desktop";
        for error in [
            bus_error("org.freedesktop.DBus.Error.AccessDenied"),
            bus_error("org.freedesktop.DBus.Error.Failed"),
            keyring::secret_service::decode_error(dbus_secret_service::Error::Locked),
            keyring::secret_service::decode_error(dbus_secret_service::Error::Prompt),
        ] {
            fail_once(&entry, error);
            assert!(load_identity(&entry, service, &store).is_err());
            assert!(matches!(entry.get_secret(), Err(keyring::Error::NoEntry)));
        }
        std::fs::write(store.path(PEERS), "[{}]").unwrap();
        fail_once(&entry, bus_error("org.freedesktop.DBus.Error.NoReply"));
        let error = load_identity(&entry, service, &store).err().unwrap();
        assert!(error.contains("preserved"));
        assert!(matches!(entry.get_secret(), Err(keyring::Error::NoEntry)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn credential_readback_retries_only_one_missing_reply() {
        let timeout = || bus_error("org.freedesktop.DBus.Error.NoReply");
        let mut reads = 0;
        let saved = read_credential(|| {
            reads += 1;
            if reads == 1 {
                Err(timeout())
            } else {
                Ok(b"expected".to_vec())
            }
        })
        .unwrap();
        assert_eq!(reads, 2);
        assert_eq!(saved.as_slice(), b"expected");

        let mut attempts = 0;
        let result = read_credential(|| {
            attempts += 1;
            Err(timeout())
        });
        assert!(result.is_err());
        assert_eq!(attempts, 2);

        for error in [
            keyring::Error::NoEntry,
            bus_error("org.freedesktop.DBus.Error.AccessDenied"),
            keyring::secret_service::decode_error(dbus_secret_service::Error::Locked),
            keyring::secret_service::decode_error(dbus_secret_service::Error::Prompt),
        ] {
            let mut first = Some(error);
            let result = read_credential(|| Err(first.take().expect("unexpected second read")));
            assert!(result.is_err());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_secret_service_write_timeout_requires_an_exact_readback() {
        let entry = credential();
        let delayed = || bus_error("org.freedesktop.DBus.Error.NoReply");

        fail_once(&entry, delayed());
        assert!(save_credential(&entry, b"first").is_err());
        assert!(matches!(entry.get_secret(), Err(keyring::Error::NoEntry)));

        // Model a successful commit whose reply was lost, then a conflicting
        // record. A retry must never replace the stored value.
        entry.set_secret(b"first").unwrap();
        fail_once(&entry, delayed());
        save_credential(&entry, b"first").unwrap();
        fail_once(&entry, delayed());
        assert!(save_credential(&entry, b"other").is_err());
        assert_eq!(entry.get_secret().unwrap(), b"first");

        fail_once(&entry, bus_error("org.freedesktop.DBus.Error.AccessDenied"));
        assert!(save_credential(&entry, b"first").is_err());
    }

    #[test]
    fn credential_missing_with_existing_trust_never_silently_rotates() {
        let (_d, store) = store();
        for name in ["peers.json", "peers.json.corrupt"] {
            let path = store.path(name);
            for content in ["[{}]", "incomplete"] {
                std::fs::write(&path, content).unwrap();
                for service in ["local.tetituts.desktop", "local.tetituts.desktop.qa"] {
                    let entry = credential();
                    let error = load_identity(&entry, service, &store).err().unwrap();
                    assert!(error.contains("preserved"));
                    assert_eq!(
                        error.contains("--profile newtest"),
                        service.ends_with(".qa")
                    );
                    assert!(matches!(entry.get_secret(), Err(keyring::Error::NoEntry)));
                    assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
                }
            }
            std::fs::remove_file(path).unwrap();
        }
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
    fn damaged_settings_do_not_resume_sharing_even_after_another_restart() {
        let (_d, s) = store();
        let clean = s.prepare_startup(45020).unwrap();
        assert!(clean.settings.is_none() && clean.notices.is_empty());
        std::fs::write(s.path(SETTINGS), b"invalid").unwrap();
        std::fs::write(s.path(PEERS), b"invalid").unwrap();
        std::fs::write(s.path(LAYOUT), b"invalid").unwrap();
        let recovered = s.prepare_startup(45020).unwrap();
        let codes: Vec<_> = recovered.notices.iter().map(|(code, _)| *code).collect();
        assert_eq!(
            codes,
            ["profile_layout", "profile_devices", "profile_settings"]
        );
        let settings = recovered.settings.unwrap();
        assert_eq!(settings.port, 45020);
        assert!(settings.clipboard_paused);
        assert!(!settings.listening && !settings.diagnostics && !settings.auto_accept_files);
        assert!(!settings.controller && !settings.shared_pointer && !settings.autostart);
        let reopened = FileStore::new(&s.dir)
            .unwrap()
            .prepare_startup(45021)
            .unwrap();
        assert!(reopened.notices.is_empty());
        assert_eq!(reopened.settings.as_ref(), Some(&settings));
        assert_eq!(s.load().unwrap().settings.as_ref(), Some(&settings));
        // A crash after saving the backup but before writing defaults must
        // also leave the clipboard paused.
        std::fs::remove_file(s.path(SETTINGS)).unwrap();
        assert!(
            s.prepare_startup(45020)
                .unwrap()
                .settings
                .unwrap()
                .clipboard_paused
        );
    }

    #[test]
    fn recovery_will_not_remove_a_manually_repaired_file() {
        let (_d, s) = store();
        let restored = Settings::default();
        s.save_settings(&restored).unwrap();
        assert!(s
            .set_aside(SETTINGS, "settings.json.corrupt", b"unreadable")
            .is_err());
        assert_eq!(s.prepare_startup(45020).unwrap().settings, Some(restored));
    }

    #[test]
    fn recovery_skips_an_occupied_backup_name() {
        let (_d, s) = store();
        std::fs::create_dir(s.path("settings.json.corrupt")).unwrap();
        std::fs::write(s.path(SETTINGS), b"bad-input").unwrap();
        let startup = s.prepare_startup(45020).unwrap();
        assert!(s.path("settings.json.corrupt").is_dir());
        assert_eq!(
            s.read("settings.json.corrupt.1").unwrap().unwrap(),
            b"bad-input"
        );
        assert!(startup.settings.unwrap().clipboard_paused);
    }

    #[test]
    fn distinct_recovery_copies_keep_previous_versions_intact() {
        let (_d, s) = store();
        for raw in [b"bad1", b"bad2", b"bad2"] {
            for file in [PEERS, SETTINGS, LAYOUT] {
                std::fs::write(s.path(file), raw).unwrap();
            }
            assert_eq!(s.load().unwrap(), Persisted::default());
        }
        for file in [PEERS, SETTINGS, LAYOUT] {
            assert_eq!(
                s.read(&format!("{file}.corrupt")).unwrap().unwrap(),
                b"bad1"
            );
            assert_eq!(
                s.read(&format!("{file}.corrupt.1")).unwrap().unwrap(),
                b"bad2"
            );
            assert!(!s.path(&format!("{file}.corrupt.2")).exists());
        }
    }

    #[test]
    fn damaged_items_are_kept_before_the_next_successful_save() {
        let (_d, s) = store();
        let bytes = br#"[{"not":"a peer"}]"#;
        std::fs::write(s.path(PEERS), bytes).unwrap();
        let loaded = s.load().unwrap();
        assert!(loaded.peers.is_empty());
        s.save_peers(&loaded.peers).unwrap();
        assert_eq!(s.read("peers.json.corrupt").unwrap().unwrap(), bytes);
        assert_eq!(s.read(PEERS).unwrap().unwrap(), b"[]");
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
