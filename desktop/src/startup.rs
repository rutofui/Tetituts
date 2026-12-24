//! Show a newly launched window once its local page has loaded. A duplicate
//! process or a failed profile never needs to show an empty WebView.

use crate::tray::MAIN_LABEL;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;
use tauri::{AppHandle, Manager, Runtime};

/// Register before the first WebView can request the per-profile update policy.
pub(super) fn with_profile<R: Runtime>(
    builder: tauri::Builder<R>,
    profile: crate::profile::Profile,
) -> tauri::Builder<R> {
    #[cfg(target_os = "linux")]
    let builder = builder.manage(linux_env(
        tauri::Env::default(),
        tauri::utils::platform::bundle_type(),
    ));
    builder.manage(profile)
}

#[cfg(target_os = "linux")]
fn linux_env(mut env: tauri::Env, kind: Option<tauri::utils::config::BundleType>) -> tauri::Env {
    // A parent AppImage may export its own location. Tauri also uses this
    // managed environment to restart, so fix it before any plugins start.
    if kind != Some(tauri::utils::config::BundleType::AppImage) {
        env.appimage = None;
        env.appdir = None;
    }
    env
}

pub(super) fn package(env: &tauri::Env) -> Result<std::path::PathBuf, &'static str> {
    let location = tauri::process::current_binary(env)
        .map_err(|_| "Could not locate Tetituts. Reopen the app from its installation folder.")?;
    if !location.is_absolute() || !location.is_file() {
        #[cfg(target_os = "linux")]
        if env.appimage.is_some() {
            return Err("The Tetituts AppImage is unavailable. Reopen it from its current location or restore the file.");
        }
        return Err("The Tetituts executable is unavailable. Reopen the app from its current location or reinstall it.");
    }
    Ok(location)
}

#[cfg(all(target_os = "linux", feature = "wayland"))]
pub(super) mod wayland;

pub(super) struct FirstWindow {
    pending: AtomicBool,
    focus: bool,
    ready: SyncSender<()>,
}

impl FirstWindow {
    pub(super) fn prepare(config: &mut tauri::Config) -> (Self, Option<Receiver<()>>) {
        let main = config
            .app
            .windows
            .iter_mut()
            .find(|w| w.label == MAIN_LABEL);
        let (visible, focus) = main
            .map(|window| {
                if config.identifier == crate::QA_ID {
                    window.title = crate::QA_TITLE.into();
                }
                (std::mem::take(&mut window.visible), window.focus)
            })
            .unwrap_or_default();
        let (ready, wait) = mpsc::sync_channel(1);
        (
            Self {
                pending: AtomicBool::new(visible),
                focus,
                ready,
            },
            visible.then_some(wait),
        )
    }

    // The normal startup path will show the window once the page is ready.
    // A repeated launch must never expose an empty or failed workspace.
    fn should_raise(&self, engine_ready: bool) -> bool {
        engine_ready && !self.pending.load(Ordering::Acquire)
    }

    pub(super) fn reopen<R: Runtime>(app: &AppHandle<R>) {
        let first = app.state::<Self>();
        if first.should_raise(app.try_state::<crate::app_rt::Rt>().is_some()) {
            crate::tray::show_main(app, crate::tray::Raise::User);
        }
    }

    pub(super) fn loaded(&self) {
        // Loading may finish before the engine and profile are ready.
        let _ = self.ready.try_send(());
    }

    pub(super) fn cancel(&self) {
        self.pending.store(false, Ordering::Release);
        self.loaded();
    }

    fn claim(&self) -> bool {
        self.pending.swap(false, Ordering::AcqRel)
    }

    pub(super) fn show_when_ready<R: Runtime>(app: &AppHandle<R>, wait: Receiver<()>) {
        let handle = app.clone();
        // Page completion is advisory. Never leave an inaccessible process
        // behind when the page fails to load or no tray host is available.
        tauri::async_runtime::spawn_blocking(move || {
            let _ = wait.recv_timeout(Duration::from_secs(6));
            let owner = handle.clone();
            let _ = handle.run_on_main_thread(move || {
                let first = owner.state::<Self>();
                if !first.claim() {
                    return;
                }
                if let Some(window) = owner.get_webview_window(MAIN_LABEL) {
                    if window.is_visible().unwrap_or(false) {
                        return;
                    }
                    if let Err(error) = window.show() {
                        eprintln!("Tetituts: could not show the workspace: {error}");
                    } else if first.focus {
                        let _ = window.set_focus();
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn package_location_uses_an_appimage_only_for_image_builds() {
        use tauri::test::{mock_builder, mock_context, noop_assets};
        use tauri::utils::config::BundleType;
        let image = tempfile::NamedTempFile::new().unwrap();
        let mut env = tauri::Env::default();
        env.appimage = Some(image.path().as_os_str().to_owned());
        env.appdir = Some("/tmp/parent".into());
        for kind in [Some(BundleType::Deb), None, Some(BundleType::AppImage)] {
            let image_build = kind == Some(BundleType::AppImage);
            let app = mock_builder()
                .manage(linux_env(env.clone(), kind))
                .build(mock_context(noop_assets()))
                .unwrap();
            assert_eq!(app.env().appdir.is_some(), image_build);
            assert_eq!(app.env().appimage.is_some(), image_build);
            let package = package(&app.env()).unwrap();
            assert_eq!(package == image.path(), image_build);
            assert_eq!(tauri::process::current_binary(&app.env()).unwrap(), package);
        }
        drop(image);
        assert!(package(&env).unwrap_err().contains("AppImage"));
        env.appimage = Some("relative.AppImage".into());
        assert!(package(&env).is_err());
    }

    fn prepare(visible: bool) -> (FirstWindow, Option<Receiver<()>>) {
        let mut config = tauri::Config::default();
        config.app.windows.push(tauri::utils::config::WindowConfig {
            label: MAIN_LABEL.into(),
            visible,
            ..Default::default()
        });
        let result = FirstWindow::prepare(&mut config);
        assert!(!config.app.windows[0].visible);
        result
    }

    #[test]
    fn qa_has_a_distinct_title_and_regular_profiles_keep_their_window_title() {
        for (id, title) in [
            ("local.tetituts.desktop", "Original"),
            (crate::QA_ID, "Tetituts QA"),
        ] {
            let mut config = tauri::Config {
                identifier: id.into(),
                ..Default::default()
            };
            config.app.windows.push(tauri::utils::config::WindowConfig {
                label: MAIN_LABEL.into(),
                title: "Original".into(),
                ..Default::default()
            });
            let _ = FirstWindow::prepare(&mut config);
            assert_eq!(config.app.windows[0].title, title);
        }
    }

    #[test]
    fn reopen_waits_for_the_engine_and_initial_window() {
        let (first, _wait) = prepare(true);
        assert!(!first.should_raise(false));
        assert!(!first.should_raise(true));
        first.loaded();
        assert!(!first.should_raise(true));
        assert!(first.claim());
        assert!(!first.should_raise(false));
        assert!(first.should_raise(true));
        let (hidden, _) = prepare(false);
        assert!(!hidden.should_raise(false));
        assert!(hidden.should_raise(true));
    }

    #[test]
    fn initial_page_is_remembered_and_a_reload_cannot_raise_the_window_again() {
        let (first, wait) = prepare(true);
        first.loaded();
        first.loaded();
        assert_eq!(wait.unwrap().try_recv(), Ok(()));
        assert!(first.claim());
        first.loaded();
        assert!(!first.claim());
    }

    #[test]
    fn an_explicitly_hidden_window_or_an_early_close_stays_hidden() {
        let (first, wait) = prepare(false);
        assert!(wait.is_none());
        assert!(!first.claim());
        for loaded in [false, true] {
            let (first, wait) = prepare(true);
            if loaded {
                first.loaded();
            }
            first.cancel();
            assert_eq!(wait.unwrap().try_recv(), Ok(()));
            assert!(!first.claim());
        }
    }
}
