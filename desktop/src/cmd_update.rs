//! Pembaruan aplikasi melalui artefak rilis yang diverifikasi oleh Tauri.

use crate::ipc::unavailable;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use crate::lifecycle::LifecyclePermit;
use serde::Serialize;
use tetituts::engine::api::EngineError;

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use std::time::{Duration, Instant};
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use tauri::{Emitter, Manager};
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use tauri_plugin_updater::{Updater, UpdaterExt};

mod downloads;

#[derive(Serialize)]
pub struct UpdateInfo {
    profile: String,
    version: String,
    enabled: bool,
    reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    download_page: Option<&'static str>,
}

#[tauri::command]
pub fn app_update_info<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    profile: tauri::State<'_, crate::profile::Profile>,
) -> UpdateInfo {
    let reason = unavailable_reason(&app);
    UpdateInfo {
        profile: profile.name.clone().unwrap_or_else(|| "default".into()),
        version: app.package_info().version.to_string(),
        enabled: reason.is_none(),
        reason,
        download_page: downloads::page(&app.config().identifier, reason.is_some()),
    }
}

/// No caller-supplied URL, filename or shell command. QA packages stay separate.
#[tauri::command]
pub async fn app_open_downloads<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<(), EngineError> {
    if downloads::page(&app.config().identifier, unavailable_reason(&app).is_some()).is_none() {
        return Err(unavailable("Downloads are unavailable for this build."));
    }
    if tauri::async_runtime::spawn_blocking(downloads::open)
        .await
        .unwrap_or(false)
    {
        Ok(())
    } else {
        Err(unavailable("Could not open your default browser."))
    }
}

const UNAVAILABLE: &str =
    "Download the package for your system. Quit Tetituts in every profile before installing.";

fn unavailable_reason<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Option<&'static str> {
    let configured = app.config().plugins.0.get("updater").is_some_and(|config| {
        config["pubkey"].as_str().is_some_and(|key| !key.is_empty())
            && config["endpoints"]
                .as_array()
                .is_some_and(|endpoints| !endpoints.is_empty())
    });
    if !configured
        || !cfg!(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux"
        ))
    {
        return Some(if app.config().identifier == crate::QA_ID {
            "To update Tetituts QA, quit all QA profiles and install a newer Tetituts QA package."
        } else {
            UNAVAILABLE
        });
    }
    #[cfg(target_os = "windows")]
    if !crate::windows_update::available() {
        return Some("Close Tetituts in every profile and use the Windows installer to update.");
    }
    #[cfg(target_os = "linux")]
    {
        use tauri::utils::{config::BundleType, platform::bundle_type};
        if bundle_type() != Some(BundleType::AppImage)
            || !app.env().appimage.is_some_and(|path| {
                let path = std::path::Path::new(&path);
                path.is_absolute() && path.is_file()
            })
        {
            return Some("In-app updates are available for AppImage. For .deb installations, download the latest package from GitHub Releases.");
        }
    }
    None
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn update_error(error: tauri_plugin_updater::Error) -> EngineError {
    EngineError::new("pembaruan_gagal", error.to_string())
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn updater<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<Updater, EngineError> {
    if let Some(reason) = unavailable_reason(app) {
        return Err(unavailable(reason));
    }
    #[cfg(target_os = "windows")]
    let local_qa = app
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|value| value["endpoints"].as_array())
        .is_some_and(|endpoints| {
            !endpoints.is_empty()
                && endpoints.iter().all(|value| {
                    value
                        .as_str()
                        .and_then(|url| tauri::Url::parse(url).ok())
                        .is_some_and(|url| crate::windows_update::qa_loopback(&url))
                })
        });
    #[cfg(not(target_os = "windows"))]
    let local_qa = false;
    let mut builder = app
        .updater_builder()
        .timeout(Duration::from_secs(20))
        .configure_client(move |client| client.https_only(!local_qa));
    if local_qa {
        builder = builder.no_proxy();
    }
    builder.build().map_err(update_error)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn ensure_idle<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<(), EngineError> {
    let rt = app.try_state::<crate::app_rt::Rt>().ok_or_else(|| {
        unavailable("The current status is unavailable. Try again when the engine is ready.")
    })?;
    // A local pointer in the snapshot says nothing about active followers.
    // Release the probe before the network operation. Installation must obtain
    // a fresh permit after download, even when this probe succeeded.
    LifecyclePermit::probe(&rt.engine)
}

#[tauri::command]
pub async fn app_update_check<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<Option<String>, EngineError> {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        Ok(updater(&app)?
            .check()
            .await
            .map_err(update_error)?
            .map(|update| update.version))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = app;
        Err(unavailable(UNAVAILABLE))
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn install_access<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> Result<
    (
        LifecyclePermit,
        tauri::State<'_, crate::profile::PackageUse>,
    ),
    EngineError,
> {
    let rt = app
        .try_state::<crate::app_rt::Rt>()
        .ok_or_else(|| unavailable("The current status is unavailable."))?;
    let permit = LifecyclePermit::acquire(&rt.engine)?;
    let usage = app
        .try_state::<crate::profile::PackageUse>()
        .ok_or_else(|| unavailable("The application package reservation is unavailable."))?;
    Ok((permit, usage))
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn reserve_package(
    usage: &crate::profile::PackageUse,
) -> Result<crate::profile::PackageInstall, EngineError> {
    usage.reserve_install().map_err(|error| EngineError::new(
        "paket_sibuk",
        format!("Could not reserve this installation. Close Tetituts in every other profile and retry. {error}"),
    ))
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[cfg(any(not(target_os = "windows"), test))]
fn install_when_idle<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    install: impl FnOnce() -> Result<(), EngineError>,
) -> Result<(), EngineError> {
    let (permit, usage) = install_access(app)?;
    let reservation = reserve_package(&usage)?;
    install()?;
    // The package has changed. Hold its reservation until process exit even if teardown times out.
    app.manage(reservation);
    permit.shutdown()
}

#[cfg(target_os = "windows")]
fn install_windows<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    update: &tauri_plugin_updater::Update,
    package: &[u8],
) -> Result<(), EngineError> {
    let (permit, usage) = install_access(app)?;
    let profile = app
        .try_state::<crate::profile::Profile>()
        .ok_or_else(|| unavailable("The active update profile is unavailable."))?;
    let reservation = reserve_package(&usage)?;
    let launch_error = |error: Box<dyn std::error::Error + Send + Sync>| {
        EngineError::new("pembaruan_gagal", error.to_string())
    };
    let prepared = crate::windows_update::Prepared::new(
        usage.directory(),
        update,
        package,
        profile.inner().clone(),
    )
    .map_err(launch_error)?;
    // The helper has created the verified installer suspended. It will not resume until this
    // process has exited. A failed actor shutdown drops Prepared and cancels the helper's job.
    permit.shutdown()?;
    if let Err(error) = prepared.approve() {
        // The actor is already stopped. Cancel the suspended helper before
        // restarting the installed app, so no unapproved installer can run.
        drop(prepared);
        drop(reservation);
        crate::windows_update::qa_report("failed", &error.to_string());
        app.restart();
    }
    app.manage(reservation);
    prepared.commit();
    crate::windows_update::qa_report("started", &update.version);
    app.exit(0);
    Ok(())
}

#[tauri::command]
pub async fn app_update_install<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    version: String,
) -> Result<(), EngineError> {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        static INSTALL: tauri::async_runtime::Mutex<()> =
            tauri::async_runtime::Mutex::const_new(());
        let _install = INSTALL.try_lock().map_err(|_| {
            EngineError::new(
                "pembaruan_berjalan",
                "An update is already being installed.",
            )
        })?;
        ensure_idle(&app)?;
        let updater = updater(&app)?;
        let mut update = updater
            .check()
            .await
            .map_err(update_error)?
            .filter(|update| update.version == version)
            .ok_or_else(|| {
                EngineError::new(
                    "versi_berubah",
                    "The release version has changed. Check for updates again.",
                )
            })?;
        #[cfg(target_os = "windows")]
        if update.download_url.scheme() != "https"
            && !crate::windows_update::qa_loopback(&update.download_url)
        {
            return Err(unavailable(
                "The Windows updater requires an HTTPS installer URL.",
            ));
        }
        update.timeout = Some(Duration::from_secs(300));
        let mut downloaded = 0;
        let mut total = None;
        let emit_progress = |phase, downloaded, total| {
            let _ = app.emit_to(
                crate::tray::MAIN_LABEL,
                "tetituts://app-update-progress",
                serde_json::json!({ "phase": phase, "downloaded": downloaded, "total": total }),
            );
        };
        // A session may have started while fetching the release metadata.
        ensure_idle(&app)?;
        emit_progress("downloading", downloaded, total);
        let mut last_progress = Instant::now();
        let package = update
            .download(
                |chunk, length| {
                    downloaded += chunk as u64;
                    total = length;
                    if last_progress.elapsed() >= Duration::from_millis(100) {
                        emit_progress("downloading", downloaded, total);
                        last_progress = Instant::now();
                    }
                },
                || {},
            )
            .await
            .map_err(update_error)?;
        emit_progress("installing", downloaded, total);
        #[cfg(target_os = "windows")]
        {
            install_windows(&app, &update, &package)
        }
        #[cfg(not(target_os = "windows"))]
        {
            install_when_idle(&app, || update.install(package).map_err(update_error))?;
            app.request_restart();
            Ok(())
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (app, version);
        Err(unavailable(UNAVAILABLE))
    }
}

#[cfg(all(
    test,
    any(target_os = "macos", target_os = "windows", target_os = "linux")
))]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn release_configuration_does_not_enable_updating_outside_appimage() {
        use tauri::test::{mock_builder, mock_context, noop_assets};

        let mut context = mock_context(noop_assets());
        context.config_mut().plugins.0.insert(
            "updater".into(),
            serde_json::json!({
                "pubkey": "test",
                "endpoints": ["https://example.invalid/latest.json"]
            }),
        );
        let app = mock_builder().build(context).unwrap();
        app.manage(crate::profile::Profile::default());
        let info = app_update_info(app.handle().clone(), app.state());
        assert!(!info.enabled);
        assert!(info.reason.unwrap().contains(".deb"));
    }

    #[test]
    fn fake_installer_requires_both_permissions_and_rolls_back_errors() {
        use crate::profile::PackageUse;
        use crate::testkit::Harness;
        use tetituts::engine::api::{EngineCommand as Cmd, Reply};

        let h = Harness::with_reply(|cmd| match cmd {
            Cmd::AcquireLifecycle => Ok(Reply::LifecyclePermit { epoch: 4 }),
            _ => Ok(Reply::Done),
        });
        let temp = tempfile::tempdir().unwrap();
        let launch = || PackageUse::acquire(temp.path(), temp.path(), Duration::ZERO);
        h.app.manage(launch().unwrap());
        let second = launch().unwrap();
        let app = h.app.handle();
        assert_eq!(
            install_when_idle(app, || panic!("other profile is running"))
                .unwrap_err()
                .code,
            "paket_sibuk"
        );
        drop(second);
        let result = install_when_idle(app, || {
            assert!(launch().is_err(), "new process must wait");
            Err(unavailable("synthetic installer failure"))
        });
        assert!(result.unwrap_err().message.contains("synthetic"));
        assert_eq!(
            h.sent(),
            vec![
                Cmd::AcquireLifecycle,
                Cmd::ReleaseLifecycle(4),
                Cmd::AcquireLifecycle,
                Cmd::ReleaseLifecycle(4)
            ]
        );
        assert!(launch().is_ok(), "failure restores shared package use");
        install_when_idle(app, || Ok(())).unwrap();
        assert!(launch().is_err(), "success keeps reservation through exit");
        assert!(h
            .sent()
            .ends_with(&[Cmd::AcquireLifecycle, Cmd::ShutdownLifecycle(4)]));
    }

    fn read_manifest_request(stream: &std::net::TcpStream) {
        use std::io::{BufRead, BufReader};

        // Accepted sockets can inherit the listener's nonblocking mode on Windows.
        stream.set_nonblocking(false).unwrap();
        let timeout = Some(Duration::from_secs(2));
        stream.set_write_timeout(timeout).unwrap();
        stream.set_read_timeout(timeout).unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        assert!(line.starts_with("GET /latest.json "));
        loop {
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
        }
    }

    #[test]
    fn qa_manifest_waits_for_delayed_headers_on_a_nonblocking_socket() {
        use std::io::Write;
        use std::net::{Ipv4Addr, TcpListener, TcpStream};

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        // A connection that `connect` already reported can still be missing
        // from a nonblocking accept queue for a moment.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(std::time::Instant::now() < deadline, "accept timed out");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("accept failed: {e}"),
            }
        };
        // Reproduce Windows inheritance on every platform.
        stream.set_nonblocking(true).unwrap();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            client
                .write_all(b"GET /latest.json HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .unwrap();
        });
        read_manifest_request(&stream);
        writer.join().unwrap();
    }

    #[test]
    #[ignore = "requires a disposable QA installer and its ephemeral Tauri signing key"]
    fn qa_handoff_verifies_signed_installer_bytes() {
        use sha2::{Digest, Sha256};
        use std::io::Write;
        use std::net::{Ipv4Addr, TcpListener};
        use tauri::test::{mock_builder, mock_context, noop_assets};

        let installer = std::fs::read(std::env::var_os("TETITUTS_QA_INSTALLER").unwrap()).unwrap();
        let public_key =
            std::fs::read_to_string(std::env::var_os("TETITUTS_QA_PUBLIC_KEY").unwrap()).unwrap();
        let signature =
            std::fs::read_to_string(std::env::var_os("TETITUTS_QA_SIGNATURE").unwrap()).unwrap();
        let version = std::env::var("TETITUTS_QA_VERSION").unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let manifest = serde_json::json!({
            "version": version,
            "url": format!("http://{address}/installer.exe"),
            "signature": signature.trim(),
        })
        .to_string();

        let mut context = mock_context(noop_assets());
        context.package_info_mut().version = "0.0.0".parse().unwrap();
        context.config_mut().plugins.0.insert(
            "updater".into(),
            serde_json::json!({
                "dangerousInsecureTransportProtocol": true,
                "requireSignedVersion": true,
                "pubkey": public_key.trim(),
                "endpoints": [format!("http://{address}/latest.json")],
            }),
        );
        let app = mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "no loopback manifest request");
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => panic!("loopback manifest server: {e}"),
                }
            };
            read_manifest_request(&stream);
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{manifest}",
                manifest.len()
            )
            .unwrap();
        });
        let updater = app
            .updater_builder()
            .timeout(Duration::from_secs(5))
            .no_proxy()
            .build()
            .unwrap();
        let mut update = tauri::async_runtime::block_on(updater.check())
            .unwrap()
            .unwrap();
        server.join().unwrap();
        assert_eq!(update.version, version);
        update.verify(&installer).unwrap();
        let digest = format!("{:x}", Sha256::digest(&installer));
        update.version = "0.0.0".into();
        assert!(update.verify(&installer).is_err());
        update.version = version;
        let mut damaged = installer;
        damaged[0] ^= 1;
        assert!(update.verify(damaged.as_slice()).is_err());
        if let Some(case) = std::env::var_os("TETITUTS_QA_OWNER_CASE") {
            assert_eq!(digest, std::env::var("TETITUTS_NSIS_PROBE_SHA").unwrap());
            qa_handoff_owner(app.handle(), std::path::Path::new(&case));
            return;
        }
        let mut receipt =
            std::fs::File::create_new(std::env::var_os("TETITUTS_QA_VERIFIED_HASH").unwrap())
                .unwrap();
        writeln!(receipt, "{digest}").unwrap();
        if let Some(receipt) = std::env::var_os("TETITUTS_QA_OWNER_RECEIPT") {
            let exe = std::env::current_exe().unwrap();
            writeln!(
                std::fs::File::create_new(receipt).unwrap(),
                "{}",
                exe.display()
            )
            .unwrap();
        }
    }

    fn qa_handoff_owner(app: &tauri::AppHandle<tauri::test::MockRuntime>, case: &std::path::Path) {
        use crate::app_rt::{Rt, SharedPerms};
        use crate::profile::{PackageUse, ProfileLock};
        use std::process::{Command, Stdio};
        use std::sync::{Arc, Mutex};
        use tetituts::engine::api::{codes, EngineCommand as Cmd};
        use tetituts::testkit::{
            net::{PeerOpts, TestPeer},
            GrantedPermissions,
        };

        struct Keeper(Option<std::process::Child>);

        impl Drop for Keeper {
            fn drop(&mut self) {
                if let Some(child) = &mut self.0 {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }

        assert!(case.join(".synthetic-fixture").is_file());
        let package = case.join("installed/tetituts-desktop.exe");
        std::fs::write(&package, b"old QA package contents").unwrap();
        let config = case.join("config");
        let profile_a = config.join("a");
        let _profile = ProfileLock::acquire(&profile_a, Duration::ZERO).unwrap();
        let launch = || PackageUse::acquire(&config, &package, Duration::ZERO);
        app.manage(launch().unwrap());
        let peer = TestPeer::start(PeerOpts::new("windows-handoff-owner").sharing());
        peer.call_ok(Cmd::SetListening(true));
        let state = peer.expect_state("QA owner listening on loopback", |state| {
            state.me.listening && state.me.port != 0
        });
        let port = state.me.port;
        app.manage(Rt {
            engine: peer.handle.clone(),
            last_state: Arc::new(Mutex::new(Some(state))),
            perms: SharedPerms::new(Box::new(GrantedPermissions::new())),
            emit: Arc::new(|_, _| {}),
            profile_dir: profile_a.clone(),
            sharing: true,
            selections: Default::default(),
            diagnostics: Default::default(),
            startup_notices: Default::default(),
        });

        peer.call_ok(Cmd::OpenPairing);
        let error = install_when_idle(app, || panic!("actor admitted update during pairing"));
        assert_eq!(error.unwrap_err().code, "sesi_aktif");
        peer.call_ok(Cmd::ClosePairing);
        let profile_b = ProfileLock::acquire(&config.join("b"), Duration::ZERO).unwrap();
        let second = launch().unwrap();
        let error = install_when_idle(app, || panic!("package still used by other profile"));
        assert_eq!(error.unwrap_err().code, "paket_sibuk");
        drop((second, profile_b));

        let abort = std::env::var_os("TETITUTS_QA_ABORT_OWNER").is_some();
        let mut keeper = Keeper(None);
        let result = install_when_idle(app, || {
            assert!(ProfileLock::acquire(&profile_a, Duration::ZERO).is_err());
            assert!(launch().is_err(), "owner must hold the package reservation");
            assert_eq!(peer.call(Cmd::OpenPairing).unwrap_err().code, "sesi_aktif");
            let child = Command::new(std::env::var_os("TETITUTS_QA_PWSH").unwrap())
                .args(["-NoProfile", "-NonInteractive", "-File"])
                .arg(std::env::var_os("TETITUTS_QA_PROBE_SCRIPT").unwrap())
                .args(["-Role", "keeper", "-Scenario", "nsis", "-CasePath"])
                .arg(case)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| unavailable(&format!("Could not start QA keeper: {e}")))?;
            let child = keeper.0.insert(child);
            let deadline = Instant::now() + Duration::from_secs(8);
            while !case.join("keeper-ready").is_file() {
                if child.try_wait().unwrap().is_some() {
                    return Err(unavailable(
                        "QA keeper exited before reserving installation",
                    ));
                }
                if Instant::now() >= deadline {
                    return Err(unavailable(
                        "QA keeper did not confirm reserving installation",
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            if abort {
                Err(unavailable("QA owner aborted after keeper was ready"))
            } else {
                Ok(())
            }
        });
        if abort {
            assert_eq!(
                result.unwrap_err().message,
                "QA owner aborted after keeper was ready"
            );
            drop(keeper);
            assert!(launch().is_ok(), "failure restored shared package use");
            assert!(ProfileLock::acquire(&profile_a, Duration::ZERO).is_err());
            peer.call_ok(Cmd::OpenPairing);
            peer.call_ok(Cmd::ClosePairing);
            return;
        }
        result.unwrap();
        let error = peer.call(Cmd::GetLayout).unwrap_err();
        assert!(matches!(
            error.code.as_str(),
            codes::ENGINE_STOPPED | codes::NOT_AVAILABLE
        ));
        assert!(std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).is_ok());
        assert!(
            launch().is_err(),
            "package remains reserved until owner exit"
        );
        // From here the external coordinator owns the live keeper.
        drop(keeper.0.take());
    }

    #[test]
    fn missing_runtime_blocks_install_before_updater_configuration() {
        use tauri::test::{mock_app, MockRuntime};

        let app = mock_app();
        let result = tauri::async_runtime::block_on(app_update_install::<MockRuntime>(
            app.handle().clone(),
            "test".into(),
        ));
        assert!(result.unwrap_err().message.contains("The current status"));
    }

    #[test]
    fn update_uses_engine_admission_before_download_and_again_at_install() {
        use crate::testkit::Harness;
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };
        use tetituts::engine::api::{EngineCommand as Cmd, Reply};

        let active = Arc::new(AtomicBool::new(true));
        let follower = active.clone();
        let reason = "Another computer is following this pointer. Turn off sharing in Settings.";
        let h = Harness::with_reply(move |cmd| match cmd {
            Cmd::AcquireLifecycle if follower.load(Ordering::Acquire) => {
                Err(EngineError::new("sesi_aktif", reason))
            }
            Cmd::AcquireLifecycle => Ok(Reply::LifecyclePermit { epoch: 7 }),
            _ => Ok(Reply::Done),
        });
        let app = h.app.handle();
        let mut state = h.set_state();
        state.pointer_on = Some(state.me.id);
        state.focus = tetituts::engine::api::FocusState::local();
        *h.rt().last_state.lock().unwrap() = Some(state);

        // No updater is configured. A busy holder must stop before the first
        // network request and propagate the actionable engine error unchanged.
        let result = tauri::async_runtime::block_on(app_update_install(app.clone(), "test".into()));
        assert_eq!(result.unwrap_err().message, reason);
        assert_eq!(h.sent(), vec![Cmd::AcquireLifecycle]);

        active.store(false, Ordering::Release);
        ensure_idle(app).unwrap();
        assert!(h
            .sent()
            .ends_with(&[Cmd::AcquireLifecycle, Cmd::ReleaseLifecycle(7)]));
        active.store(true, Ordering::Release);
        let result = install_when_idle(app, || panic!("a session started during download"));
        assert_eq!(result.unwrap_err().message, reason);
        assert_eq!(h.sent().last(), Some(&Cmd::AcquireLifecycle));
    }
}
