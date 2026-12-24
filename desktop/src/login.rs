//! One login item per installed channel, managed by the default profile only.
//! Keep the original Tetituts name so upgrades can repair legacy entries.
//! System-wide settings and OS overrides belong to the user or administrator.
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

pub(crate) struct LoginItem(pub PathBuf);

fn name(identifier: &str) -> io::Result<&'static str> {
    match identifier {
        crate::APP_ID => Ok("Tetituts"),
        crate::QA_ID => Ok("Tetituts-QA"),
        _ => Err(io::Error::other("Unknown application identifier")),
    }
}

fn executable(path: &Path) -> io::Result<&str> {
    path.to_str()
        .filter(|p| path.is_absolute() && !p.chars().any(char::is_control))
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "Invalid path for a login item"))
}

impl LoginItem {
    pub fn apply<R: tauri::Runtime>(
        &self,
        app: &tauri::AppHandle<R>,
        enabled: bool,
    ) -> io::Result<()> {
        #[cfg(unix)]
        use tauri::Manager;
        let id = &app.config().identifier;
        let name = name(id)?;
        let path = enabled.then(|| executable(&self.0)).transpose()?;
        #[cfg(target_os = "linux")]
        {
            let dir = app
                .path()
                .config_dir()
                .map_err(io::Error::other)?
                .join("autostart");
            let file = dir.join(format!("{name}.desktop"));
            let data = path.map(|exe| desktop_entry(name, exe)).transpose()?;
            sync_file(&file, data, |old| owns_desktop_entry(name, old))
        }
        #[cfg(target_os = "macos")]
        {
            let dir = app
                .path()
                .home_dir()
                .map_err(io::Error::other)?
                .join("Library/LaunchAgents");
            let file = dir.join(format!("{name}.plist"));
            let data = path.map(|exe| agent(name, id, exe)).transpose()?;
            sync_file(&file, data, |old| owns_agent(name, id, old))
        }
        #[cfg(windows)]
        {
            sync_registry(name, path, &self.0)
        }
    }
}

#[cfg(any(unix, test))]
fn sync_file(
    file: &Path,
    data: Option<Vec<u8>>,
    owns: impl FnOnce(&[u8]) -> bool,
) -> io::Result<()> {
    use std::fs;
    use std::io::Write;
    // Do not follow a link, replace a user's custom launcher, or strip an
    // override such as Hidden=true. A missing item while disabled is normal.
    let exists = match fs::symlink_metadata(file) {
        Ok(meta) => {
            if !meta.is_file() || meta.len() > 64 * 1024 {
                return Err(io::Error::new(
                    ErrorKind::AlreadyExists,
                    "Unexpected kind of login item",
                ));
            }
            let old = fs::read(file)?;
            if !owns(&old) {
                return Err(io::Error::new(
                    ErrorKind::AlreadyExists,
                    "A different login item has the same name",
                ));
            }
            if data.as_ref() == Some(&old) {
                return Ok(());
            }
            true
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    let Some(data) = data else {
        return if exists {
            fs::remove_file(file)
        } else {
            Ok(())
        };
    };
    let parent = file
        .parent()
        .ok_or_else(|| io::Error::other("No login directory"))?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(&data)?;
    temp.as_file().sync_all()?;
    if exists {
        temp.persist(file)
    } else {
        temp.persist_noclobber(file)
    }
    .map(|_| ())
    .map_err(|e| e.error)
}

// The Desktop Entry spec has two levels of escaping. Quote a single Exec
// argument, escape literal field codes, then escape the key file's backslashes.
#[cfg(any(target_os = "linux", test))]
fn desktop_entry(name: &str, exe: &str) -> io::Result<Vec<u8>> {
    // GIO checks that argv[0] exists before it expands %% to %. For these
    // paths use env to exec the literal argument, without invoking a shell.
    // env interprets an '=' in this position as a variable assignment.
    let launcher = if exe.contains('%') {
        if exe.contains('=') {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Ambiguous launcher path",
            ));
        }
        "/usr/bin/env -- "
    } else {
        ""
    };
    let mut arg = String::from("\"");
    for c in exe.chars() {
        match c {
            '"' | '`' | '$' | '\\' => arg.push('\\'),
            '%' => arg.push('%'),
            _ => {}
        }
        arg.push(c);
    }
    arg.push('"');
    let arg = arg.replace('\\', "\\\\");
    Ok(format!("[Desktop Entry]\nType=Application\nVersion=1.0\nName={name}\nComment={name} startup script\nExec={launcher}{arg}\nStartupNotify=false\nTerminal=false\n").into_bytes())
}

#[cfg(any(target_os = "linux", test))]
fn owns_desktop_entry(name: &str, data: &[u8]) -> bool {
    let prefix = format!("[Desktop Entry]\nType=Application\nVersion=1.0\nName={name}\nComment={name} startup script\nExec=");
    std::str::from_utf8(data)
        .ok()
        .and_then(|s| s.strip_prefix(&prefix))
        .and_then(|s| {
            s.trim_end()
                .strip_suffix("\nStartupNotify=false\nTerminal=false")
        })
        .is_some_and(|s| {
            if s.chars().any(char::is_control) {
                return false;
            }
            // auto-launch 0.6 wrote an unquoted path and a trailing space.
            // Keep ambiguous commands with options for the user to review.
            if let Some(path) = s.strip_suffix(' ') {
                return path.starts_with('/')
                    && !path.contains(['"', '\''])
                    && !path.contains(" -")
                    && !path.contains(" /")
                    && !path.ends_with(' ');
            }
            let Some(path) = s
                .strip_prefix("/usr/bin/env -- ")
                .unwrap_or(s)
                .strip_prefix('"')
                .and_then(|p| p.strip_suffix('"'))
            else {
                return false;
            };
            if !path.starts_with('/') {
                return false;
            }
            // Accept exactly one argument generated by desktop_entry. In
            // particular never remove an edited command like "app" --profile "x".
            let mut decoded = String::new();
            let mut chars = path.chars();
            while let Some(ch) = chars.next() {
                match ch {
                    '\\' if chars.next() == Some('\\') => match chars.next() {
                        Some(c @ ('"' | '`' | '$')) => decoded.push(c),
                        Some('\\') if chars.next() == Some('\\') => decoded.push('\\'),
                        _ => return false,
                    },
                    '%' if chars.next() == Some('%') => decoded.push('%'),
                    '"' | '\\' | '%' => return false,
                    _ => decoded.push(ch),
                }
            }
            desktop_entry(name, &decoded).is_ok_and(|entry| data == entry)
        })
}

#[cfg(any(target_os = "macos", test))]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Agent {
    label: String,
    associated_bundle_identifiers: Vec<String>,
    program_arguments: [String; 1],
    run_at_load: bool,
}

#[cfg(any(target_os = "macos", test))]
fn agent(name: &str, id: &str, exe: &str) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    plist::to_writer_xml(
        &mut data,
        &Agent {
            label: name.to_owned(),
            associated_bundle_identifiers: vec![id.to_owned()],
            program_arguments: [exe.to_owned()],
            run_at_load: true,
        },
    )
    .map_err(io::Error::other)?;
    Ok(data)
}

#[cfg(any(target_os = "macos", test))]
fn owns_agent(name: &str, id: &str, data: &[u8]) -> bool {
    // Legacy launch agents included an empty AssociatedBundleIdentifiers.
    plist::from_bytes::<Agent>(data).is_ok_and(|agent| {
        agent.label == name
            && agent.run_at_load
            && agent.program_arguments[0].starts_with('/')
            && (agent.associated_bundle_identifiers.is_empty()
                || agent.associated_bundle_identifiers == [id])
    })
}

#[cfg(any(windows, test))]
fn run_command(exe: &str) -> io::Result<String> {
    // HKCU Run is a command line. Include both quotes in its length limit.
    let command = format!("\"{exe}\"");
    if exe.contains('"') || command.encode_utf16().count() > 260 {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Unsupported path for Run",
        ));
    }
    Ok(command)
}

#[cfg(any(windows, test))]
fn owns_command(old: &str, current: &Path) -> bool {
    let old = old.trim_end();
    let path = old
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(old);
    !path.contains('"')
        && (Path::new(path) == current
            || path.rsplit_once('\\').is_some_and(|(_, bin)| {
                bin.eq_ignore_ascii_case("tetituts-desktop.exe")
                    || bin.eq_ignore_ascii_case("Tetituts.exe")
                    || bin.eq_ignore_ascii_case("tetituts-qa.exe")
            }))
}

#[cfg(windows)]
fn sync_registry(name: &str, path: Option<&str>, current: &Path) -> io::Result<()> {
    use windows_registry::CURRENT_USER;
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    let wanted = path.map(run_command).transpose()?;
    // windows-registry returns an HRESULT, not a raw Win32 error.
    const FILE_NOT_FOUND: i32 = 0x80070002u32 as i32;
    let old = match CURRENT_USER.open(RUN).and_then(|k| k.get_string(name)) {
        Ok(old) => Some(old),
        Err(e) if e.code().0 == FILE_NOT_FOUND => None,
        Err(e) => return Err(e.into()),
    };
    if old == wanted {
        return Ok(());
    }
    if old.is_some_and(|s| !owns_command(&s, current)) {
        return Err(io::Error::new(
            ErrorKind::AlreadyExists,
            "A different login item has the same name",
        ));
    }
    match wanted {
        Some(command) => CURRENT_USER.create(RUN)?.set_string(name, command)?,
        None => CURRENT_USER
            .options()
            .write()
            .open(RUN)?
            .remove_value(name)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "local.tetituts.desktop";

    #[test]
    fn channels_have_separate_login_items_and_unsuitable_paths_fail() {
        assert_eq!(name(ID).unwrap(), "Tetituts");
        assert_ne!(
            name(ID).unwrap(),
            name("local.tetituts.desktop.qa").unwrap()
        );
        assert!(name("other").is_err());
        assert!(executable(Path::new("relative")).is_err());
        let root = tempfile::tempdir().unwrap();
        assert!(executable(&root.path().join("Téti tuts &%")).is_ok());
        assert!(executable(&root.path().join("broken\nHidden=true")).is_err());
    }

    #[test]
    fn xdg_login_repairs_path_and_preserves_user_entries() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("autostart");
        let file = dir.join("Tetituts.desktop");
        let sync = |path: Option<&str>| {
            sync_file(
                &file,
                path.map(|p| desktop_entry("Tetituts", p)).transpose()?,
                |old| owns_desktop_entry("Tetituts", old),
            )
        };
        sync(None).unwrap();
        assert!(!dir.exists());
        sync(Some("/opt/Tetituts")).unwrap();
        let read = || std::fs::read_to_string(&file).unwrap();
        let legacy = read().replace("\"/opt/Tetituts\"", "/opt/Tetituts ");
        std::fs::write(&file, legacy.trim_end()).unwrap();
        let path = "/home/Zoë/Apps & 100%/${HOME}/`b`/\"quote\"/\\Tetituts.AppImage";
        sync(Some(path)).unwrap();
        let current = read();
        assert!(current.contains(
            r#"Exec=/usr/bin/env -- "/home/Zoë/Apps & 100%%/\\${HOME}/\\`b\\`/\\"quote\\"/\\\\Tetituts.AppImage""#
        ));
        assert!(!owns_desktop_entry("Tetituts-QA", current.as_bytes()));
        assert_eq!(
            sync(Some("/home/100%/a=b")).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(read(), current);
        sync(Some(path)).unwrap();
        sync(None).unwrap();
        assert!(!file.exists());
        for user in [
            current.replace("AppImage\"", "AppImage\" --profile \"office\""),
            current.replace("AppImage\"", "AppImage\" --port 41080"),
            current.replace("AppImage\"", "AppImage\" \"/extra\""),
            desktop_entry("Tetituts", "/opt/Tetituts")
                .map(|entry| {
                    String::from_utf8(entry)
                        .unwrap()
                        .replace("\"/opt/Tetituts\"", "/opt/Tetituts --profile work ")
                })
                .unwrap(),
            current + "Hidden=true\n",
            "[Desktop Entry]\nExec=/usr/bin/other\n".into(),
        ] {
            std::fs::write(&file, &user).unwrap();
            assert!(sync(Some("/opt/Tetituts")).is_err());
            assert!(sync(None).is_err());
            assert_eq!(read(), user);
        }
    }

    #[cfg(unix)]
    #[test]
    fn never_follows_a_login_item_symlink() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("Tetituts.desktop");
        let other = root.path().join("other");
        std::fs::write(&other, "unrelated").unwrap();
        std::os::unix::fs::symlink(&other, &file).unwrap();
        for data in [None, Some(vec![])] {
            assert!(sync_file(&file, data, |_| true).is_err());
        }
        assert!(file.is_symlink());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "unrelated");
    }

    #[test]
    fn launch_agent_represents_one_argument_and_recognizes_only_its_own_label() {
        let path = "/Volumes/Work & Home/<Paired>/Tetituts.app/Contents/MacOS/tetituts-desktop";
        let data = agent("Tetituts", ID, path).unwrap();
        let parsed: Agent = plist::from_bytes(&data).unwrap();
        assert_eq!(parsed.program_arguments, [path]);
        assert!(owns_agent("Tetituts", ID, &data));
        assert!(!owns_agent("Tetituts-QA", ID, &data));
        assert!(!owns_agent("Tetituts", "other", &data));
        let mut legacy = parsed;
        legacy.associated_bundle_identifiers.clear();
        let mut old = Vec::new();
        plist::to_writer_xml(&mut old, &legacy).unwrap();
        assert!(owns_agent("Tetituts", ID, &old));
    }

    #[test]
    fn windows_run_quotes_the_executable_and_preserves_custom_commands() {
        let path = r"C:\Users\Test User\Tetituts\tetituts-desktop.exe";
        let command = run_command(path).unwrap();
        assert_eq!(command, format!("\"{path}\""));
        let moved = Path::new(r"D:\Tetituts\tetituts-desktop.exe");
        assert!(owns_command(&command, moved));
        assert!(owns_command(&format!("{path} "), moved));
        assert!(!owns_command(&format!("{command} --profile qa"), moved));
        assert!(!owns_command(r"C:\Other.exe", moved));
        assert!(run_command("bad\"path").is_err());
        assert!(run_command(&"a".repeat(258)).is_ok());
        assert!(run_command(&"🦀".repeat(130)).is_err());
    }
}
