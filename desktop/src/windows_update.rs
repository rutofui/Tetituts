//! User-mode NSIS handoff. The application holds its actor and package reservation until a
//! separate copy has created the installer suspended. Startup fails closed across both processes.

mod process;

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_updater::{Update, UpdaterExt};
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ};

use crate::profile::{lock_exclusive, open_lock, package_directory};
use process::{Identity, Installer};

const DIR: &str = "windows-update";
const INTENT: &str = "intent.json";
const KEEPER: &str = "keeper.exe";
const REPAIR: &str = "repair.exe";
const INSTALLER: &str = "installer.exe";
const KEEPER_LOCK: &str = "windows-keeper.lock";
const KEEPER_ID: &str = "keeper-identity.json";
const INSTALLER_ID: &str = "installer-identity.json";
const APPROVED: &str = "approved";
const INSTALLING: &str = "installing";
const RECEIPT: &str = "nsis-receipt";
const COMPLETE: &str = "complete.json";
const FAILURE: &str = "failure.txt";
const HELPER_ARG: &str = "--internal-tetituts-windows-update";
pub(crate) const SUCCESSOR_ARG: &str = "--internal-tetituts-update-successor";
const BUSY: &str =
    "Tetituts is updating. Wait for installation to finish before opening another profile.";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Serialize, Deserialize)]
struct Intent {
    version: String,
    manifest: serde_json::Value,
    owner: Identity,
    profile: crate::profile::Profile,
    installer_sha: String,
}

#[derive(Serialize, Deserialize)]
struct Complete {
    version: String,
    app_sha: String,
    uninstaller_sha: String,
}

pub(crate) enum Startup {
    Continue,
    Busy,
    Repairing,
}

fn invalid(detail: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, detail)
}

fn verify_directories(path: &Path, count: usize) -> io::Result<()> {
    for directory in path.ancestors().take(count) {
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid(
                "Windows update data must be in the ordinary Tetituts configuration directory.",
            ));
        }
    }
    Ok(())
}

fn installer_target() -> io::Result<PathBuf> {
    let base =
        std::env::var_os("LOCALAPPDATA").ok_or_else(|| invalid("LOCALAPPDATA unavailable"))?;
    Ok(PathBuf::from(base).join("Tetituts/tetituts-desktop.exe"))
}

fn verify_supported_package(package: &Path) -> io::Result<()> {
    if package.canonicalize()? != installer_target()?.canonicalize()? {
        return Err(invalid(
            "Windows handoff requires the standard current-user NSIS installation.",
        ));
    }
    Ok(())
}

pub(crate) fn qa_host() -> bool {
    cfg!(feature = "windows-update-qa")
        && std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
        && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted")
}

fn runtime_enabled() -> bool {
    cfg!(feature = "windows-update") && (!cfg!(feature = "windows-update-qa") || qa_host())
}

pub(crate) fn available() -> bool {
    runtime_enabled()
        && std::env::current_exe()
            .and_then(|package| verify_supported_package(&package))
            .is_ok()
}

pub(crate) fn qa_loopback(url: &tauri::Url) -> bool {
    qa_host()
        && url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port() == Some(43871)
}

pub(crate) fn qa_after_start(app: AppHandle, update: Option<String>) {
    if !qa_host() {
        return;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let deadline = Instant::now() + Duration::from_secs(15);
        while app
            .try_state::<crate::app_rt::Rt>()
            .and_then(|rt| rt.state())
            .is_none()
        {
            if Instant::now() >= deadline {
                qa_report("error", "The engine did not publish a state.");
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        qa_report("ready", &app.package_info().version.to_string());
        if let Some(version) = update {
            if let Err(error) =
                tauri::async_runtime::block_on(crate::cmd_update::app_update_install(app, version))
            {
                qa_report("error", &error.message);
            }
        }
    });
}

pub(crate) fn qa_report(kind: &str, detail: &str) {
    if qa_host() {
        if let Some(path) = std::env::var_os("TETITUTS_QA_UPDATE_RESULT") {
            let path = PathBuf::from(path);
            if path.is_absolute() {
                if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
                    let _ = writeln!(file, "{kind}:{detail}");
                }
            }
        }
    }
}

pub(crate) fn has_pending(directory: &Path) -> io::Result<bool> {
    directory.join(DIR).try_exists()
}

fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| invalid("Missing journal directory"))?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    // Keep the temporary path alive until the Windows write-through move has completed.
    let temporary = file.into_temp_path();
    process::replace(&temporary, path)
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    Ok(write_file(path, &serde_json::to_vec(value)?)?)
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_reader(File::open(path)?)?)
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn sha_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn copy_running_app(destination: &Path) -> io::Result<File> {
    let source = std::env::current_exe()?;
    verify_supported_package(&source)?;
    let bytes = fs::read(source)?;
    write_file(destination, &bytes)?;
    let mut pin = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(destination)?;
    let mut hash = Sha256::new();
    io::copy(&mut pin, &mut hash)?;
    if format!("{:x}", hash.finalize()) != sha(&bytes) {
        return Err(invalid(
            "Copied Tetituts recovery helper did not match the running executable.",
        ));
    }
    Ok(pin)
}

pub(crate) struct Prepared {
    child: Option<Child>,
    transaction: PathBuf,
    committed: bool,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if !self.committed {
            if let Some(child) = &mut self.child {
                let _ = child.kill();
                let _ = child.wait();
            }
            let _ = fs::remove_dir_all(&self.transaction);
        }
    }
}

impl Prepared {
    pub fn new(
        directory: &Path,
        update: &Update,
        bytes: &[u8],
        profile: crate::profile::Profile,
    ) -> Result<Self> {
        verify_directories(directory, 3)?;
        let transaction = directory.join(DIR);
        fs::create_dir(&transaction)?;
        let mut prepared = Self {
            child: None,
            transaction,
            committed: false,
        };
        update.verify(bytes)?;
        if !bytes.starts_with(b"MZ") {
            return Err(invalid("Windows handoff accepts a signed NSIS executable.").into());
        }
        let intent = Intent {
            version: update.version.clone(),
            manifest: update.raw_json.clone(),
            owner: Identity::current()?,
            profile,
            installer_sha: sha(bytes),
        };
        let executable = prepared.transaction.join(KEEPER);
        let _pin = copy_running_app(&executable)?;
        write_file(&prepared.transaction.join(INSTALLER), bytes)?;
        write_json(&prepared.transaction.join(INTENT), &intent)?;
        let child = prepared.child.insert(
            Command::new(&executable)
                .arg(HELPER_ARG)
                .arg(&prepared.transaction)
                .spawn()?,
        );
        let deadline = Instant::now() + Duration::from_secs(12);
        while !prepared.transaction.join(INSTALLER_ID).is_file() {
            if let Some(status) = child.try_wait()? {
                let failure =
                    fs::read_to_string(prepared.transaction.join(FAILURE)).unwrap_or_default();
                return Err(format!(
                    "Windows update helper stopped before handoff ({status}). {failure}"
                )
                .into());
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Windows installer was not ready for handoff.",
                )
                .into());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let keeper: Identity = read_json(&prepared.transaction.join(KEEPER_ID))?;
        let installer: Identity = read_json(&prepared.transaction.join(INSTALLER_ID))?;
        if keeper.pid != child.id()
            || keeper.image.canonicalize()? != executable.canonicalize()?
            || installer.image.canonicalize()?
                != prepared.transaction.join(INSTALLER).canonicalize()?
            || !keeper.alive()?
            || !installer.alive()?
        {
            return Err(invalid(
                "Windows helper did not prove possession of the suspended installer.",
            )
            .into());
        }
        Ok(prepared)
    }

    pub fn approve(&self) -> Result<()> {
        Ok(write_file(&self.transaction.join(APPROVED), b"approved")?)
    }

    pub fn commit(mut self) {
        self.committed = true;
    }
}

fn completed(transaction: &Path, target: &Path, version: &str) -> Result<bool> {
    let path = transaction.join(COMPLETE);
    if !path.try_exists()? {
        return Ok(false);
    }
    let complete: Complete = read_json(&path)?;
    if complete.version != version {
        return Ok(false);
    }
    let uninstall = target.with_file_name("uninstall.exe");
    let expected_target = installer_target()?;
    let installation = expected_target
        .parent()
        .ok_or_else(|| invalid("Missing install directory"))?;
    Ok(target.is_file()
        && uninstall.is_file()
        && sha_file(target)? == complete.app_sha
        && sha_file(&uninstall)? == complete.uninstaller_sha
        && process::registration_matches(installation, version)?)
}

/// Explicit operator action after a verified manual installer restored the package. The
/// installed version and registry must match, and none of the old writers can still be live.
pub(crate) fn reconcile_manual<R: Runtime>(
    app: &AppHandle<R>,
    config: &Path,
    target: &Path,
    version: &str,
) -> Result<()> {
    verify_supported_package(target)?;
    let installed = &app.package_info().version;
    if installed.to_string() != version {
        return Err(invalid(
            "The manually installed Tetituts version did not match the requested version.",
        )
        .into());
    }
    let directory = package_directory(config, target)?;
    let transaction = directory.join(DIR);
    verify_directories(&transaction, 4)?;
    let gate = open_lock(&directory.join("gate"))?;
    lock_exclusive(&gate, Duration::ZERO, BUSY)?;
    let keeper = open_lock(&directory.join(KEEPER_LOCK))?;
    lock_exclusive(&keeper, Duration::ZERO, BUSY)?;
    let usage = open_lock(&directory.join("usage"))?;
    lock_exclusive(&usage, Duration::ZERO, BUSY)?;
    for name in [KEEPER_ID, INSTALLER_ID] {
        let identity = transaction.join(name);
        if identity.try_exists()? && read_json::<Identity>(&identity)?.alive()? {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, BUSY).into());
        }
    }
    let intent: Intent = read_json(&transaction.join(INTENT))?;
    let pending = intent.version.parse()?;
    if intent.owner.alive()? || installed.cmp(&pending).is_lt() {
        return Err(invalid("Quit the previous instance and install the pending version or a newer signed version first.").into());
    }
    let expected = installer_target()?;
    let parent = expected
        .parent()
        .ok_or_else(|| invalid("Missing install directory"))?;
    if !target.with_file_name("uninstall.exe").is_file()
        || !process::registration_matches(parent, version)?
    {
        return Err(invalid(
            "The manually restored current-user NSIS registration or files are incomplete.",
        )
        .into());
    }
    let archive = tempfile::Builder::new()
        .prefix("manual-repair-")
        .tempdir_in(directory)?;
    process::replace(&transaction, &archive.path().join(DIR))?;
    let _ = archive.keep();
    Ok(())
}

/// Runs before the normal profile and engine are opened. The same package gate is checked
/// once more in PackageUse::acquire, closing the interval between this lookup and normal launch.
pub(crate) fn startup<R: Runtime>(
    app: &AppHandle<R>,
    config: &Path,
    target: &Path,
    successor: bool,
) -> Result<Startup> {
    let directory = package_directory(config, target)?;
    if !has_pending(&directory)? {
        return Ok(Startup::Continue);
    }
    verify_directories(&directory, 3)?;
    let gate = open_lock(&directory.join("gate"))?;
    if let Err(error) = lock_exclusive(&gate, Duration::from_secs(2), BUSY) {
        return if error.kind() == io::ErrorKind::WouldBlock {
            Ok(Startup::Busy)
        } else {
            Err(error.into())
        };
    }
    let keeper_lock = open_lock(&directory.join(KEEPER_LOCK))?;
    let handoff_wait = Duration::from_secs(if successor { 15 } else { 2 });
    if let Err(error) = lock_exclusive(&keeper_lock, handoff_wait, BUSY) {
        return if error.kind() == io::ErrorKind::WouldBlock {
            Ok(Startup::Busy)
        } else {
            Err(error.into())
        };
    }
    let transaction = directory.join(DIR);
    if !has_pending(&directory)? {
        return Ok(Startup::Continue);
    }
    verify_directories(&transaction, 4)?;
    for name in [KEEPER_ID, INSTALLER_ID] {
        let path = transaction.join(name);
        if path.try_exists()? && !read_json::<Identity>(&path)?.wait(handoff_wait)? {
            return Ok(Startup::Busy);
        }
    }
    if completed(
        &transaction,
        target,
        &app.package_info().version.to_string(),
    )? || (!transaction.join(INSTALLING).try_exists()?
        && !transaction.join(APPROVED).try_exists()?)
    {
        for delay in [50, 100, 200, 400, 800, 0] {
            match fs::remove_dir_all(&transaction) {
                Ok(()) => break,
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) if delay != 0 && matches!(e.raw_os_error(), Some(32 | 33 | 145)) => {
                    std::thread::sleep(Duration::from_millis(delay))
                }
                Err(e) => return Err(e.into()),
            }
        }
        return Ok(Startup::Continue);
    }
    if !available() {
        return Err(invalid("A verified Windows installation is pending. Use the signed Tetituts installer to repair it.").into());
    }
    if successor {
        return Err(invalid("Tetituts could not verify the completed Windows installation. Reopen the app to retry authenticated repair.").into());
    }
    let usage = open_lock(&directory.join("usage"))?;
    if let Err(error) = lock_exclusive(&usage, Duration::ZERO, BUSY) {
        return if error.kind() == io::ErrorKind::WouldBlock {
            Ok(Startup::Busy)
        } else {
            Err(error.into())
        };
    }
    // Start a fresh copy of the running executable. Never launch bytes from a previous cached helper.
    let repair = transaction.join(REPAIR);
    let _pin = copy_running_app(&repair)?;
    write_json(
        &transaction.join("repair-owner.json"),
        &Identity::current()?,
    )?;
    let mut child = Command::new(repair)
        .arg(HELPER_ARG)
        .arg(&transaction)
        .arg("repair")
        .spawn()?;
    if let Err(error) = Identity::child(&child)
        .map_err(Into::into)
        .and_then(|identity| write_json(&transaction.join(KEEPER_ID), &identity))
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(Startup::Repairing)
}

pub(crate) fn helper_args(args: &[String]) -> Option<(&Path, bool)> {
    if args.first().is_some_and(|arg| arg == HELPER_ARG) {
        Some((
            args.get(1).map_or(Path::new(""), Path::new),
            args.get(2).is_some_and(|arg| arg == "repair"),
        ))
    } else {
        None
    }
}

pub(crate) fn run_helper(transaction: &Path, repair: bool) -> Result<()> {
    if !runtime_enabled() {
        return Err(invalid("This Tetituts build uses manual Windows updates.").into());
    }
    // Only the updater plugin is initialized. No profile, engine, tray or webview is opened.
    let mut context = crate::context();
    context.config_mut().app.windows.clear();
    let app = tauri::Builder::<tauri::Wry>::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)?;
    let target = installer_target()?;
    let config = app.path().app_config_dir()?;
    let directory = package_directory(&config, &target)?;
    let expected = directory.join(DIR);
    verify_directories(&expected, 4)?;
    let current = std::env::current_exe()?.canonicalize()?;
    let keeper = expected.join(KEEPER);
    let repair_helper = repair
        && expected
            .join(REPAIR)
            .canonicalize()
            .is_ok_and(|path| path == current);
    if transaction.canonicalize()? != expected.canonicalize()?
        || (!repair_helper && current != keeper.canonicalize()?)
    {
        return Err(invalid("Unrecognized Tetituts update helper.").into());
    }
    let lock = open_lock(&directory.join(KEEPER_LOCK))?;
    lock_exclusive(&lock, Duration::from_secs(2), BUSY)?;
    let transaction = expected;
    let result = install(&app, &transaction, &target, repair);
    if let Err(error) = &result {
        let _ = write_file(&transaction.join(FAILURE), error.to_string().as_bytes());
    }
    result?;
    drop(lock);
    Ok(())
}

fn install<R: Runtime>(
    app: &tauri::App<R>,
    transaction: &Path,
    target: &Path,
    repair: bool,
) -> Result<()> {
    let intent: Intent = read_json(&transaction.join(INTENT))?;
    let repair_owner = transaction.join("repair-owner.json");
    let owner = if repair && repair_owner.try_exists()? {
        read_json(&repair_owner)?
    } else {
        intent.owner
    };
    let updater = app
        .updater_builder()
        .version_comparator(|current, release| release.version >= current)
        .build()?;
    let update = updater
        .restore_update(intent.manifest)?
        .ok_or_else(|| invalid("Cached package would downgrade this Tetituts installation."))?;
    if update.version != intent.version {
        return Err(invalid("Cached installer version changed.").into());
    }
    let path = transaction.join(INSTALLER);
    let mut pin = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&path)?;
    let mut package = Vec::new();
    pin.read_to_end(&mut package)?;
    if !package.starts_with(b"MZ") || sha(&package) != intent.installer_sha {
        return Err(invalid("Staged NSIS installer does not match the approved package.").into());
    }
    update.verify(&package)?;
    let receipt = transaction.join(RECEIPT);
    if receipt.try_exists()? {
        fs::remove_file(&receipt)?;
    }
    let mut args = std::ffi::OsString::from("/S /NS /UPDATE /TETITUTS_RECEIPT=\"");
    args.push(&receipt);
    args.push("\"");
    #[cfg(feature = "windows-update-qa")]
    let fault = std::env::var("TETITUTS_QA_UPDATE_FAULT");
    #[cfg(not(feature = "windows-update-qa"))]
    let fault: std::result::Result<String, std::env::VarError> =
        Err(std::env::VarError::NotPresent);
    let pause = match fault.as_deref() {
        Ok("installing") if qa_host() => Some(" /TETITUTS_QA_PAUSE=\""),
        Ok("precopy") if qa_host() => Some(" /TETITUTS_QA_PRECOPY=\""),
        _ => None,
    };
    if let Some(argument) = pause {
        args.push(argument);
        args.push(transaction.join("nsis-paused"));
        args.push("\"");
    }
    let installation = target
        .parent()
        .ok_or_else(|| invalid("Missing install directory"))?;
    args.push(" /D=");
    args.push(installation);
    if qa_host() && fault.as_deref() == Ok("refuse") {
        let result = Installer::suspended(&transaction.join("missing-installer.exe"), &args);
        return Err(match result {
            Err(error) => format!("refused-installer: {error}").into(),
            Ok(_) => invalid("Unexpectedly created the missing QA installer.").into(),
        });
    }
    let installer = Installer::suspended(&path, &args)?;
    write_json(&transaction.join(KEEPER_ID), &Identity::current()?)?;
    write_json(&transaction.join(INSTALLER_ID), &installer.identity()?)?;
    let deadline = Instant::now() + Duration::from_secs(45);
    while !transaction.join(APPROVED).try_exists()? {
        if !owner.alive()? || Instant::now() >= deadline {
            return Err(invalid("The old Tetituts process did not authorize installation.").into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if !owner.wait(Duration::from_secs(45))? {
        return Err(invalid("The old Tetituts process still owns its profile.").into());
    }
    let directory = transaction
        .parent()
        .ok_or_else(|| invalid("Missing package directory"))?;
    let usage = open_lock(&directory.join("usage"))?;
    lock_exclusive(&usage, Duration::from_secs(2), BUSY)?;
    write_file(&transaction.join(INSTALLING), b"installing")?;
    let exit = installer.run(Duration::from_secs(300))?;
    if exit != 0
        || fs::read_to_string(&receipt)? != intent.version
        || !process::registration_matches(installation, &intent.version)?
    {
        return Err(invalid("NSIS did not confirm a successful installation.").into());
    }
    let uninstall = target.with_file_name("uninstall.exe");
    for path in [target, uninstall.as_path()] {
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)?
            .sync_all()?;
    }
    let complete = Complete {
        version: intent.version,
        app_sha: sha_file(target)?,
        uninstaller_sha: sha_file(&uninstall)?,
    };
    write_json(&transaction.join(COMPLETE), &complete)?;
    let mut successor = Command::new(target);
    successor.arg(SUCCESSOR_ARG);
    if let Some(profile) = intent.profile.name {
        successor.arg("--profile").arg(profile);
    }
    successor.arg("--port").arg(intent.profile.port.to_string());
    successor.spawn()?;
    Ok(())
}
