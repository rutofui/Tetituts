//! Profil aplikasi: `--profile <nama>` dan `--port <n>`.
//!
//! Profil bawaan (tanpa
//! `--profile`) tidak mengubah apa pun: nama perangkat, direktori, dan akun
//! keyring sama dengan perilaku lama (`peer.rs`). Pemakaian nyata oleh WS-40.
//!
//! Aturan nama profil (KONTRAK WS-02, K-9; himpunan karakter sama dengan
//! `desktop/packaging/run-profile.sh`, `[A-Za-z0-9._-]+`): 1..=32 karakter dari
//! `[A-Za-z0-9._-]`, bukan `.` atau `..` (nama dipakai sebagai komponen direktori dan
//! akun keyring), tidak diawali `-` (agar `--profile --port` tidak salah terbaca), dan
//! bukan `default` (tanpa memandang huruf besar/kecil; dicadangkan untuk profil bawaan).
//! Catatan: APFS bawaan tidak peka huruf, jadi `Uji` dan `uji` berbagi direktori.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod reopen;

/// The file stays in place. The OS releases ownership when this handle closes.
pub struct ProfileLock {
    // Stop accepting launches before the file is unlocked.
    listener: Mutex<Option<reopen::Listener>>,
    directory: PathBuf,
    _file: File,
}

impl ProfileLock {
    pub fn acquire(directory: &Path, wait: Duration) -> io::Result<Self> {
        private_directory(directory)?;
        let file = open_lock(&directory.join("profile.lock"))?;
        lock_exclusive(
            &file,
            wait,
            "This Tetituts profile is already open. Quit the other Tetituts instance and try again.",
        )?;
        Ok(Self {
            listener: Mutex::new(None),
            directory: directory.to_owned(),
            _file: file,
        })
    }

    /// Register activation as soon as the profile is ours. Sign-in may take
    /// longer than a second launch can wait for the profile lock.
    pub fn open(
        directory: &Path,
        wait: Duration,
        allow_raise: bool,
        show: impl Fn() + Send + 'static,
    ) -> io::Result<Option<Self>> {
        let Some(owner) = Self::open_or_raise(directory, wait, allow_raise)? else {
            return Ok(None);
        };
        if let Err(error) = owner.listen(show) {
            eprintln!("Tetituts: could not register window activation: {error}");
        }
        Ok(Some(owner))
    }

    /// None means the existing owner was signalled. Keep lock contention
    /// errors for explicit port overrides, upgrades and older versions.
    fn open_or_raise(
        directory: &Path,
        wait: Duration,
        allow_raise: bool,
    ) -> io::Result<Option<Self>> {
        let start = Instant::now();
        let grace = if allow_raise {
            wait.min(Duration::from_millis(150))
        } else {
            wait
        };
        match Self::acquire(directory, grace) {
            Ok(lock) => return Ok(Some(lock)),
            Err(e) if !allow_raise || e.kind() != io::ErrorKind::WouldBlock => return Err(e),
            Err(_) => (),
        }
        if reopen::request(directory).is_ok() {
            return Ok(None);
        }
        // The other process might still be starting or quitting.
        match Self::acquire(directory, wait.saturating_sub(start.elapsed())) {
            Err(e)
                if e.kind() == io::ErrorKind::WouldBlock && reopen::request(directory).is_ok() =>
            {
                Ok(None)
            }
            result => result.map(Some),
        }
    }

    fn listen(&self, show: impl Fn() + Send + 'static) -> io::Result<()> {
        let mut listener = self.listener.lock().unwrap_or_else(|e| e.into_inner());
        if listener.is_none() {
            *listener = Some(reopen::Listener::start(&self.directory, show)?);
        }
        Ok(())
    }

    pub fn stop_listening(&self) {
        self.listener
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
}

pub(crate) fn private_directory(path: &Path) -> io::Result<()> {
    let mut dirs = fs::DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
    dirs.create(path)?;
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(io::Error::other("Expected a private profile directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub(crate) fn open_lock(path: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

pub(crate) fn lock_exclusive(file: &File, wait: Duration, busy: &'static str) -> io::Result<()> {
    let deadline = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
            Err(std::fs::TryLockError::WouldBlock) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(io::Error::new(io::ErrorKind::WouldBlock, busy));
                }
                std::thread::sleep(remaining.min(Duration::from_millis(50)));
            }
        }
    }
}

pub(crate) fn package_directory(config_root: &Path, package: &Path) -> io::Result<PathBuf> {
    use sha2::{Digest, Sha256};

    #[cfg(target_os = "windows")]
    let path = match package.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let (Some(parent), Some(name)) = (package.parent(), package.file_name()) else {
                return Err(error);
            };
            parent.canonicalize()?.join(name)
        }
        Err(error) => return Err(error),
    };
    #[cfg(not(target_os = "windows"))]
    let path = package.canonicalize()?;
    // A package replacement changes file identity but preserves its path.
    let key = format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()));
    Ok(config_root.join("package-locks").join(key))
}

/// Running profiles hold shared usage locks. Launch and installation serialize
/// on the gate so a shared lock can be replaced without admitting a new profile.
pub struct PackageUse {
    gate: PathBuf,
    usage: Arc<File>,
}

impl PackageUse {
    pub fn acquire(config_root: &Path, package: &Path, wait: Duration) -> io::Result<Self> {
        let directory = package_directory(config_root, package)?;
        private_directory(&directory)?;
        let gate = directory.join("gate");
        let launch = open_lock(&gate)?;
        lock_exclusive(&launch, wait, "Tetituts is updating. Wait and try again.")?;
        #[cfg(target_os = "windows")]
        if crate::windows_update::has_pending(&directory)? {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Tetituts has a pending Windows installation.",
            ));
        }
        let usage = open_lock(&directory.join("usage"))?;
        usage.try_lock_shared().map_err(io::Error::from)?;
        Ok(Self {
            gate,
            usage: Arc::new(usage),
        })
    }

    pub fn reserve_install(&self) -> io::Result<PackageInstall> {
        let gate = open_lock(&self.gate)?;
        lock_exclusive(&gate, Duration::ZERO, "Tetituts is updating.")?;
        self.usage.unlock()?;
        if let Err(error) = lock_exclusive(
            &self.usage,
            Duration::ZERO,
            "Quit Tetituts in the other profiles before installing the update.",
        ) {
            restore_shared(&self.usage, gate)?;
            return Err(error);
        }
        Ok(PackageInstall {
            gate: Some(gate),
            usage: Arc::clone(&self.usage),
        })
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn directory(&self) -> &Path {
        self.gate.parent().expect("package gate has a directory")
    }
}

pub struct PackageInstall {
    gate: Option<File>,
    usage: Arc<File>,
}

impl Drop for PackageInstall {
    fn drop(&mut self) {
        if let Some(gate) = self.gate.take() {
            if self.usage.unlock().is_err() {
                std::mem::forget(gate);
            } else {
                let _ = restore_shared(&self.usage, gate);
            }
        }
    }
}

fn restore_shared(usage: &File, gate: File) -> io::Result<()> {
    if let Err(error) = usage.try_lock_shared().map_err(io::Error::from) {
        // If the OS cannot restore usage tracking, keep the gate closed until exit.
        std::mem::forget(gate);
        return Err(error);
    }
    Ok(())
}

pub const DEFAULT_PORT: u16 = 24832;
pub const MAX_NAME_LEN: usize = 32;
const KEYRING_ACCOUNT: &str = "device-identity-v1";

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(target_os = "windows", derive(serde::Serialize, serde::Deserialize))]
pub struct Profile {
    /// `None` = profil bawaan.
    pub name: Option<String>,
    pub port: u16,
}

impl Default for Profile {
    fn default() -> Self {
        Profile {
            name: None,
            port: DEFAULT_PORT,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileDirs {
    pub config: PathBuf,
    pub receive: PathBuf,
    pub cache: PathBuf,
}

fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > MAX_NAME_LEN {
        return Err(format!(
            "The profile name must contain 1 to {MAX_NAME_LEN} characters (received {}).",
            name.len()
        ));
    }
    if name.eq_ignore_ascii_case("default") {
        return Err("The name \"default\" is reserved for the default profile.".into());
    }
    if name.starts_with('-') {
        return Err(format!(
            "The profile name \"{name}\" must not start with '-'."
        ));
    }
    if name.ends_with('.') {
        return Err(format!("The profile name \"{name}\" is not allowed."));
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(
            stem.as_bytes(),
            [b'C', b'O', b'M', b'0'..=b'9'] | [b'L', b'P', b'T', b'0'..=b'9']
        )
    {
        return Err(format!(
            "The profile name \"{name}\" is reserved by the system."
        ));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(format!(
            "The profile name \"{name}\" can contain only ASCII letters, digits, '.', '_', and '-'."
        ));
    }
    Ok(())
}

fn parse_port(value: &str) -> Result<u16, String> {
    match value.parse::<u32>() {
        Ok(n) if (1..=65535).contains(&n) => Ok(n as u16),
        _ => Err(format!(
            "--port requires an integer between 1 and 65535 (received \"{value}\")."
        )),
    }
}

/// Mengurai argumen (tanpa nama program). Mengenali `--profile <v>`,
/// `--profile=<v>`, `--port <n>`, `--port=<n>`; argumen lain (mis. `-psn_...`
/// dari macOS, `--self-test`) diabaikan. Pengulangan: yang terakhir berlaku.
pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Profile, String> {
    let mut profile = Profile::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f == "--profile" || f == "--port" => {
                (f.to_string(), Some(v.to_string()))
            }
            _ => (arg, None),
        };
        match flag.as_str() {
            "--profile" => {
                let value = match inline {
                    Some(v) => v,
                    None => iter.next().ok_or("--profile requires a name.")?,
                };
                validate_name(&value)?;
                // APFS tak peka huruf, Keychain peka: kanonikkan supaya `Uji`
                // dan `uji` satu profil (direktori dan akun keyring sama).
                profile.name = Some(value.to_ascii_lowercase());
            }
            "--port" => {
                let value = match inline {
                    Some(v) => v,
                    None => iter.next().ok_or("--port requires a number.")?,
                };
                profile.port = parse_port(&value)?;
            }
            _ => {}
        }
    }
    Ok(profile)
}

impl Profile {
    /// Nama host untuk profil bawaan; `"<host> (<profil>)"` untuk lainnya.
    pub fn device_name(&self, host: &str) -> String {
        // Keep the distinguishing suffix even for a long Unicode hostname.
        const MAX: usize = tetituts::proto::MAX_NAME_BYTES;
        let suffix = self
            .name
            .as_ref()
            .map(|name| format!(" ({name})"))
            .unwrap_or_default();
        let end = host.floor_char_boundary(MAX.saturating_sub(suffix.len()));
        format!("{}{suffix}", host[..end].trim_end())
    }

    /// Subdirektori profil di bawah `base` (profil bawaan = `base` apa adanya).
    pub fn subdir(&self, base: &Path) -> PathBuf {
        match &self.name {
            None => base.to_path_buf(),
            Some(name) => base.join("profiles").join(name),
        }
    }

    /// Folder penerimaan profil non-bawaan: `<Downloads>/Tetituts-<profil>` (bukan
    /// `<Downloads>/profiles/<profil>` yang janggal di folder Unduhan).
    pub fn dirs(&self, config: &Path, download: Option<&Path>, cache: &Path) -> ProfileDirs {
        let receive = match (download, &self.name) {
            (Some(dir), Some(name)) => dir.join(format!("Tetituts-{name}")),
            (Some(dir), None) => dir.to_path_buf(),
            (None, _) => PathBuf::new(),
        };
        ProfileDirs {
            config: self.subdir(config),
            receive,
            cache: self.subdir(cache),
        }
    }

    /// Akun keyring: `device-identity-v1` atau `device-identity-v1/<profil>`.
    pub fn keyring_account(&self) -> String {
        match &self.name {
            None => KEYRING_ACCOUNT.to_string(),
            Some(name) => format!("{KEYRING_ACCOUNT}/{name}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Profile, String> {
        parse_args(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn profile_lock_excludes_other_processes_and_releases_after_crash() {
        const CHILD_DIR: &str = "TETITUTS_TEST_PROFILE_LOCK_CHILD";
        if let Some(dir) = std::env::var_os(CHILD_DIR) {
            let dir = Path::new(&dir);
            let _usage = PackageUse::acquire(dir, &dir.join("package"), Duration::ZERO).unwrap();
            let held = ProfileLock::acquire(dir, Duration::ZERO).unwrap();
            let opened = dir.join("opened");
            held.listen(move || fs::write(&opened, []).unwrap())
                .unwrap();
            fs::write(dir.join("ready"), []).unwrap();
            // The parent kills this process without running destructors.
            std::thread::sleep(Duration::from_secs(15));
            panic!("lock test parent did not finish");
        }
        let temp = tempfile::tempdir().unwrap();
        let profile_dir = args(&["--profile=Uji"]).unwrap().subdir(temp.path());
        fs::create_dir_all(&profile_dir).unwrap();
        let package = profile_dir.join("package");
        fs::write(&package, []).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "profile::tests::profile_lock_excludes_other_processes_and_releases_after_crash",
                "--test-threads=1",
            ])
            .env(CHILD_DIR, &profile_dir)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !profile_dir.join("ready").exists() {
            assert!(Instant::now() < deadline && child.try_wait().unwrap().is_none());
            std::thread::sleep(Duration::from_millis(10));
        }
        let alias = args(&["--profile=uji"]).unwrap().subdir(temp.path());
        assert!(
            matches!(ProfileLock::acquire(&alias, Duration::from_millis(50)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock)
        );
        assert!(matches!(
            ProfileLock::open_or_raise(&alias, Duration::ZERO, false),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock
        ));
        assert!(!profile_dir.join("opened").exists());
        assert!(ProfileLock::open_or_raise(&alias, Duration::ZERO, true)
            .unwrap()
            .is_none());
        while !profile_dir.join("opened").exists() {
            assert!(Instant::now() < deadline && child.try_wait().unwrap().is_none());
            std::thread::sleep(Duration::from_millis(10));
        }
        let _other = ProfileLock::acquire(&temp.path().join("other"), Duration::ZERO).unwrap();
        let usage = PackageUse::acquire(&profile_dir, &package, Duration::ZERO).unwrap();
        assert!(matches!(
            usage.reserve_install(),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock
        ));
        child.kill().unwrap();
        child.wait().unwrap();
        let next = ProfileLock::open_or_raise(&alias, Duration::ZERO, true)
            .unwrap()
            .unwrap();
        next.listen(|| {}).unwrap(); // stale sockets are reclaimed by the new owner
        next.stop_listening();
        assert!(reopen::request(&alias).is_err());
        let _installer = usage.reserve_install().unwrap();
    }

    #[test]
    fn launch_during_sign_in_reaches_the_owner_before_engine_start() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let owner = ProfileLock::open(dir.path(), Duration::ZERO, true, move || {
            tx.send(()).unwrap();
        })
        .unwrap()
        .unwrap();
        // No engine or window has been created. Explicit overrides must
        // still fail without raising this profile.
        assert!(matches!(
            ProfileLock::open(dir.path(), Duration::ZERO, false, || {}),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock
        ));
        assert!(rx.try_recv().is_err());
        assert!(ProfileLock::open(dir.path(), Duration::ZERO, true, || {})
            .unwrap()
            .is_none());
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(owner);
        assert!(reopen::request(dir.path()).is_err());
    }

    #[test]
    fn repeat_launch_only_raises_its_own_profile_and_stop_is_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        let first = ProfileLock::acquire(&a, Duration::ZERO).unwrap();
        let second = ProfileLock::acquire(&b, Duration::ZERO).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let other = tx.clone();
        first.listen(move || tx.send("a").unwrap()).unwrap();
        second.listen(move || other.send("b").unwrap()).unwrap();
        for (directory, expected) in [(&a, "a"), (&b, "b"), (&a, "a")] {
            assert!(ProfileLock::open_or_raise(directory, Duration::ZERO, true)
                .unwrap()
                .is_none());
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), expected);
        }
        first.stop_listening();
        first.stop_listening();
        assert!(
            matches!(ProfileLock::open_or_raise(&a, Duration::ZERO, true),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock)
        );
        drop(second);
        assert!(rx.try_recv().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn activation_supports_long_private_paths_and_reclaims_stale_sockets() {
        use std::os::unix::fs::FileTypeExt;
        let temp = tempfile::tempdir().unwrap();
        let directory = temp
            .path()
            .join("Téti tuts ".repeat(12))
            .join("profiles")
            .join("a".repeat(MAX_NAME_LEN));
        let socket = directory.join("reopen.sock");
        assert!(socket.as_os_str().len() > 108);
        let lock = ProfileLock::acquire(&directory, Duration::ZERO).unwrap();
        for _ in 0..2 {
            let (tx, rx) = std::sync::mpsc::channel();
            lock.listen(move || tx.send(()).unwrap()).unwrap();
            assert!(fs::symlink_metadata(&socket)
                .unwrap()
                .file_type()
                .is_socket());
            assert!(ProfileLock::open_or_raise(&directory, Duration::ZERO, true)
                .unwrap()
                .is_none());
            rx.recv_timeout(Duration::from_secs(2)).unwrap();
            lock.stop_listening();
            assert!(!socket.try_exists().unwrap());
            let stale = temp.path().join("stale.sock");
            drop(std::os::unix::net::UnixDatagram::bind(&stale).unwrap());
            fs::rename(stale, &socket).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn activation_never_replaces_an_unrelated_file_or_link() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("reopen.sock");
        let target = temp.path().join("other");
        fs::write(&target, b"keep").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let lock = ProfileLock::acquire(temp.path(), Duration::ZERO).unwrap();
        assert!(lock.listen(|| {}).is_err());
        assert!(path.is_symlink());
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"keep").unwrap();
        assert!(lock.listen(|| {}).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"keep");
        assert_eq!(fs::read(&target).unwrap(), b"keep");
    }

    #[test]
    fn package_reservation_excludes_other_profiles_and_launches() {
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().join("installed-app");
        let other_package = temp.path().join("other-app");
        fs::write(&package, []).unwrap();
        fs::write(&other_package, []).unwrap();
        let first = PackageUse::acquire(temp.path(), &package, Duration::ZERO).unwrap();
        let second = PackageUse::acquire(temp.path(), &package, Duration::ZERO).unwrap();
        let other = PackageUse::acquire(temp.path(), &other_package, Duration::ZERO).unwrap();
        assert!(matches!(
            first.reserve_install(),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock
        ));
        assert!(matches!(
            second.reserve_install(),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock
        ));
        let _independent = other.reserve_install().unwrap();
        drop(second);
        let installer = first.reserve_install().unwrap();
        assert!(matches!(
            PackageUse::acquire(temp.path(), &package, Duration::ZERO),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock
        ));
        assert!(first.reserve_install().is_err());
        drop(installer);
        let next = PackageUse::acquire(temp.path(), &package, Duration::ZERO).unwrap();
        assert!(next.reserve_install().is_err());
        drop(first);
        assert!(next.reserve_install().is_ok());
    }

    #[test]
    fn no_arguments_gives_default_profile() {
        let p = args(&[]).unwrap();
        assert_eq!(p, Profile::default());
        assert_eq!(p.port, 24832);
        assert_eq!(p.name, None);
    }

    #[test]
    fn parses_profile_and_port_in_both_forms() {
        let p = args(&["--profile", "uji-2", "--port", "30000"]).unwrap();
        assert_eq!(p.name.as_deref(), Some("uji-2"));
        assert_eq!(p.port, 30000);
        let p = args(&["--profile=b", "--port=1"]).unwrap();
        assert_eq!((p.name.as_deref(), p.port), (Some("b"), 1));
        assert_eq!(args(&["--port", "65535"]).unwrap().port, 65535);
    }

    #[test]
    fn ignores_unrelated_arguments() {
        let p = args(&[
            "-psn_0_12345",
            "--self-test",
            "ui",
            "--profile",
            "a",
            "--x=1",
        ])
        .unwrap();
        assert_eq!(p.name.as_deref(), Some("a"));
        assert_eq!(p.port, DEFAULT_PORT);
    }

    #[test]
    fn rejects_invalid_names() {
        let long = "a".repeat(33);
        for bad in [
            "",
            "default",
            "Default",
            "DEFAULT",
            "a b",
            "a/b",
            "a\\b",
            ".",
            "..",
            "...",
            "x..",
            "-x",
            "--port",
            "é",
            "a:b",
            long.as_str(),
        ] {
            assert!(args(&["--profile", bad]).is_err(), "harus ditolak: {bad:?}");
        }
        assert!(args(&["--profile"]).is_err());
        let ok = "a".repeat(32);
        assert!(args(&["--profile", &ok]).is_ok());
        assert!(args(&["--profile", "0-9"]).is_ok());
    }

    #[test]
    fn accepts_the_run_profile_sh_character_set() {
        // run-profile.sh menerima `^[A-Za-z0-9._-]+$`; contoh dari review m-3.
        for good in ["Uji.1", "uji_b", "Besar", "a.b-c_D", ".x"] {
            let p = args(&["--profile", good]).unwrap_or_else(|e| panic!("{good}: {e}"));
            assert_eq!(p.name.as_deref(), Some(good.to_ascii_lowercase().as_str()));
        }
        let p = args(&["--profile", "Uji.1"]).unwrap();
        assert_eq!(
            p.subdir(Path::new("/c")),
            PathBuf::from("/c/profiles/uji.1")
        );
        assert_eq!(p.keyring_account(), "device-identity-v1/uji.1");
    }

    #[test]
    fn profile_name_is_lowercased_for_dirs_and_keyring() {
        // review-WS-02-ulang-1 m-baru-1: `Uji` dan `uji` harus profil yang sama.
        let p = args(&["--profile", "Uji"]).unwrap();
        assert_eq!(p.name.as_deref(), Some("uji"));
        assert_eq!(p.subdir(Path::new("/c")), PathBuf::from("/c/profiles/uji"));
        assert_eq!(p.keyring_account(), "device-identity-v1/uji");
        assert_eq!(p, args(&["--profile=uji"]).unwrap());
    }

    #[test]
    fn rejects_invalid_ports() {
        for bad in ["0", "65536", "-1", "abc", "", "1.5", "99999999999"] {
            assert!(args(&["--port", bad]).is_err(), "harus ditolak: {bad:?}");
        }
        assert!(args(&["--port"]).is_err());
    }

    #[test]
    fn last_occurrence_wins() {
        let p = args(&[
            "--profile",
            "a",
            "--profile",
            "b",
            "--port",
            "2",
            "--port=3",
        ])
        .unwrap();
        assert_eq!((p.name.as_deref(), p.port), (Some("b"), 3));
    }

    #[test]
    fn device_name_suffix_only_for_non_default() {
        assert_eq!(Profile::default().device_name("Mac-Ahmad"), "Mac-Ahmad");
        let p = args(&["--profile", "uji"]).unwrap();
        assert_eq!(p.device_name("Mac-Ahmad"), "Mac-Ahmad (uji)");
    }

    #[test]
    fn default_profile_keeps_base_directories_and_keyring_account() {
        let p = Profile::default();
        let d = p.dirs(Path::new("/c"), Some(Path::new("/d")), Path::new("/k"));
        assert_eq!(d.config, PathBuf::from("/c"));
        assert_eq!(d.receive, PathBuf::from("/d"));
        assert_eq!(d.cache, PathBuf::from("/k"));
        assert_eq!(p.keyring_account(), "device-identity-v1");
    }

    #[test]
    fn named_profile_uses_subdirectories_and_account() {
        let p = args(&["--profile", "b"]).unwrap();
        let d = p.dirs(Path::new("/c"), Some(Path::new("/d")), Path::new("/k"));
        assert_eq!(d.config, PathBuf::from("/c/profiles/b"));
        assert_eq!(d.receive, PathBuf::from("/d/Tetituts-b"));
        assert_eq!(d.cache, PathBuf::from("/k/profiles/b"));
        assert_eq!(p.keyring_account(), "device-identity-v1/b");
        let without_downloads = p.dirs(Path::new("/c"), None, Path::new("/k"));
        assert!(without_downloads.receive.as_os_str().is_empty());
    }
}
