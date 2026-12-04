//! Profil aplikasi: `--profile <nama>` dan `--port <n>`.
//!
//! Semua fungsi di sini murni (tanpa I/O, tanpa env). Profil bawaan (tanpa
//! `--profile`) tidak mengubah apa pun: nama perangkat, direktori, dan akun
//! keyring sama dengan perilaku lama (`peer.rs`). Pemakaian nyata oleh WS-40.
//!
//! Aturan nama profil (KONTRAK WS-02, K-9; himpunan karakter sama dengan
//! `desktop/packaging/run-profile.sh`, `[A-Za-z0-9._-]+`): 1..=32 karakter dari
//! `[A-Za-z0-9._-]`, bukan `.` atau `..` (nama dipakai sebagai komponen direktori dan
//! akun keyring), tidak diawali `-` (agar `--profile --port` tidak salah terbaca), dan
//! bukan `default` (tanpa memandang huruf besar/kecil; dicadangkan untuk profil bawaan).
//! Catatan: APFS bawaan tidak peka huruf, jadi `Uji` dan `uji` berbagi direktori.

use std::path::{Path, PathBuf};

pub const DEFAULT_PORT: u16 = 24832;
pub const MAX_NAME_LEN: usize = 32;
const KEYRING_ACCOUNT: &str = "device-identity-v1";

#[derive(Clone, Debug, PartialEq, Eq)]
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
    if name == "." || name == ".." {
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
        match &self.name {
            None => host.to_string(),
            Some(name) => format!("{host} ({name})"),
        }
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
    pub fn dirs(&self, config: &Path, download: &Path, cache: &Path) -> ProfileDirs {
        let receive = match &self.name {
            None => download.to_path_buf(),
            Some(name) => download.join(format!("Tetituts-{name}")),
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
        for good in ["Uji.1", "uji_b", "Besar", "a.b-c_D", "...", "x.."] {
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
        let d = p.dirs(Path::new("/c"), Path::new("/d"), Path::new("/k"));
        assert_eq!(d.config, PathBuf::from("/c"));
        assert_eq!(d.receive, PathBuf::from("/d"));
        assert_eq!(d.cache, PathBuf::from("/k"));
        assert_eq!(p.keyring_account(), "device-identity-v1");
    }

    #[test]
    fn named_profile_uses_subdirectories_and_account() {
        let p = args(&["--profile", "b"]).unwrap();
        let d = p.dirs(Path::new("/c"), Path::new("/d"), Path::new("/k"));
        assert_eq!(d.config, PathBuf::from("/c/profiles/b"));
        assert_eq!(d.receive, PathBuf::from("/d/Tetituts-b"));
        assert_eq!(d.cache, PathBuf::from("/k/profiles/b"));
        assert_eq!(p.keyring_account(), "device-identity-v1/b");
    }
}
