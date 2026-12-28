//! Runtime desktop: merakit engine (`tetituts::engine`) dengan adaptor per OS,
//! penyimpanan berkas, dan jembatan `EngineEvent` -> webview. Menghasilkan `Rt`
//! (`app_rt.rs`) yang didaftarkan ke Tauri lewat `app.manage`.
//!
//! Lapisan tipis dan dapat diuji tanpa Wry: [`build`] menerima semua bagian (`Parts`)
//! sehingga tes memberi adaptor testkit, identitas dalam memori, dan `emit` perekam.
//! [`start`] hanya mengumpulkan bagian nyata (direktori Tauri, keyring, adaptor OS).

use crate::app_rt::{Emit, Rt, SharedPerms, EV_DIAGNOSIS, EV_LAYOUT_PREVIEW, EV_NOTICE};
use crate::app_rt::{EV_PAIRING, EV_TRANSFER};
use crate::profile::{Profile, ProfileDirs};
use crate::store::FileStore;
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use tetituts::engine::api::{
    AppState, DesktopBackend, DesktopSession, EngineCommand, EngineConfig, EngineEvent, Settings,
    Store,
};
use tetituts::engine::{start_with, EngineEnv};
use tetituts::identity::Identity;
use tetituts::ports::Adapters;
use tetituts::proto::OfferId;

/// Kait yang dipanggil jembatan untuk tiap `AppState` baru (tray, pemutar skrip uji).
pub type StateHook = Box<dyn FnMut(&AppState) + Send>;

/// Kait yang dipanggil jembatan saat `PairingPrompt` tiba (memunculkan jendela utama).
pub type PromptHook = Box<dyn FnMut() + Send>;

/// Kait yang dipanggil jembatan saat `Notice` tiba (mis. overlay `identify` di peer).
pub type NoticeHook = Box<dyn FnMut(&str, &str) + Send>;

/// Semua bagian yang dibutuhkan satu runtime.
pub struct Parts {
    pub cfg: EngineConfig,
    pub identity: Identity,
    pub adapters: Adapters,
    pub store: Box<dyn Store>,
    pub env: EngineEnv,
    pub emit: Emit,
    pub profile_dir: std::path::PathBuf,
    pub on_state: Vec<StateHook>,
}

/// Jembatan event yang belum berjalan: dijalankan SETELAH `Rt` didaftarkan
/// (`tray::on_state` boleh membaca `app.state::<Rt>()`).
pub struct Bridge {
    rt: Rt,
    events: Receiver<EngineEvent>,
    hooks: Vec<StateHook>,
    on_prompt: Vec<PromptHook>,
    on_notice: Vec<NoticeHook>,
}

impl Bridge {
    /// Tambah kait `PairingPrompt` (dipanggil sebelum event diteruskan ke webview).
    pub fn on_pairing_prompt(mut self, hook: PromptHook) -> Self {
        self.on_prompt.push(hook);
        self
    }

    /// Tambah kait `Notice` (dipanggil sebelum event diteruskan ke webview).
    pub fn on_notice(mut self, hook: NoticeHook) -> Self {
        self.on_notice.push(hook);
        self
    }

    /// Satu thread: `State` -> `Rt::publish_state` + kait; lainnya -> `emit`.
    /// Berhenti sendiri saat engine berhenti (kanal event ditutup). Galat membuat thread
    /// diteruskan ke pemanggil (`start` -> dialog fatal), bukan panik.
    pub fn spawn(self) -> io::Result<JoinHandle<()>> {
        let Bridge {
            rt,
            events,
            mut hooks,
            mut on_prompt,
            mut on_notice,
        } = self;
        std::thread::Builder::new()
            .name("tetituts-events".into())
            .spawn(move || {
                while let Ok(event) = events.recv() {
                    rt.diagnostics.observe(&event);
                    let name = match &event {
                        EngineEvent::State(state) => {
                            rt.publish_state(state.clone());
                            for hook in &mut hooks {
                                hook(state);
                            }
                            continue;
                        }
                        EngineEvent::PairingPrompt { .. } => {
                            // Jendela utama bisa tersembunyi (tray): kode dan tombol Cocok
                            // harus terlihat di perangkat tujuan.
                            for hook in &mut on_prompt {
                                hook();
                            }
                            EV_PAIRING
                        }
                        EngineEvent::PairingReview { .. } | EngineEvent::PairingResult { .. } => {
                            EV_PAIRING
                        }
                        EngineEvent::LayoutPreview { .. } => EV_LAYOUT_PREVIEW,
                        EngineEvent::Transfer { .. } => EV_TRANSFER,
                        EngineEvent::Diagnosis { .. } => EV_DIAGNOSIS,
                        EngineEvent::Notice { code, message } => {
                            for hook in &mut on_notice {
                                hook(code, message);
                            }
                            EV_NOTICE
                        }
                    };
                    if let Ok(payload) = serde_json::to_value(&event) {
                        (rt.emit)(name, payload);
                    }
                }
            })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum FileDecision {
    Offer,
    Conflict,
}

/// Notify once per decision, even if an accepted offer and its conflict are
/// consecutive snapshots. Never expose names or paths on the lock screen.
fn notify_new_offers(
    state: &AppState,
    previous: &mut HashSet<(OfferId, FileDecision)>,
    window_state: impl Fn() -> Option<(bool, bool, bool)>,
    mut notify: impl FnMut(String, &str, &str) -> bool,
    mut request_attention: impl FnMut(),
) {
    use tetituts::engine::api::{TransferDirection, TransferState};
    let mut pending = HashSet::new();
    for t in &state.transfers {
        if t.direction != TransferDirection::Receive {
            continue;
        }
        let (decision, title, body) = match &t.state {
            TransferState::Offered => (
                FileDecision::Offer,
                "Incoming file transfer",
                "Open Tetituts to review the offer.",
            ),
            TransferState::Conflict { .. } => (
                FileDecision::Conflict,
                "File names need your attention",
                "Open Tetituts to choose how to save the remaining files before time runs out.",
            ),
            _ => continue,
        };
        let key = (t.offer, decision);
        pending.insert(key);
        if previous.contains(&key) {
            continue;
        }
        let Some((visible, focused, minimized)) = window_state() else {
            continue;
        };
        if visible && focused && !minimized {
            continue;
        }
        if !notify(tetituts::engine::api::hexid::encode(&t.offer), title, body) {
            request_attention();
        }
    }
    *previous = pending;
}

fn incoming_file_notifications<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> StateHook {
    use tauri::{Emitter, Manager};
    use tauri_plugin_notification::NotificationExt;

    let app = app.clone();
    let open = app.clone();
    if let Err(e) = app.notification().on_action(move |action| {
        let pointer = action
            .notification()
            .is_some_and(|n| n.extra().contains_key("pointer"));
        let offer = action
            .notification()
            .and_then(|n| n.extra().get("offer"))
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let handle = open.clone();
        let _ = open.run_on_main_thread(move || {
            crate::tray::show_main(&handle, crate::tray::Raise::User);
            if !pointer {
                let _ = handle.emit_to(crate::tray::MAIN_LABEL, "tetituts://open-transfers", offer);
            }
        });
    }) {
        eprintln!("Tetituts: notification actions are unavailable: {e}");
    }
    let mut previous = HashSet::new();
    Box::new(move |state| {
        let window = || app.get_webview_window(crate::tray::MAIN_LABEL);
        notify_new_offers(
            state,
            &mut previous,
            || {
                let w = window()?;
                Some((
                    w.is_visible().unwrap_or(false),
                    w.is_focused().unwrap_or(false),
                    w.is_minimized().unwrap_or(false),
                ))
            },
            |offer, title, body| {
                app.notification()
                    .builder()
                    .title(title)
                    .extra("offer", offer)
                    .body(body)
                    .show()
                    .inspect_err(|e| {
                        eprintln!(
                            "Tetituts: could not show the incoming transfer notification: {e}"
                        )
                    })
                    .is_ok()
            },
            || {
                if let Some(w) = window() {
                    let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
                }
            },
        );
    })
}

/// Menjalankan engine dan membangun `Rt` + jembatan (belum berjalan).
/// `adapters.permissions` dibungkus `SharedPerms`: engine dan perintah
/// `os_permissions_*` memegang adaptor yang sama.
pub fn build(parts: Parts) -> io::Result<(Rt, Bridge)> {
    let Parts {
        mut cfg,
        identity,
        adapters,
        store,
        env,
        emit,
        profile_dir,
        on_state,
    } = parts;
    let Adapters {
        sink,
        source,
        monitors,
        clipboard,
        session,
        permissions,
        power,
        ble,
    } = adapters;
    let perms = SharedPerms::new(permissions);
    let adapters = Adapters {
        sink,
        source,
        monitors,
        clipboard,
        session,
        permissions: Box::new(perms.clone()),
        power,
        ble,
    };
    // TITIK PASANG WS-31: engine selalu memasang kait berbagi (T1: produksi bila `env.hooks`
    // kosong, atau kait uji), jadi perintah berbagi selalu diteruskan ke engine. `Rt` dengan
    // `sharing: false` (Notice `belum_tersedia`) kini hanya dibuat oleh runtime uji.
    let sharing = true;
    let diagnostics = crate::diagnostics::Log::start(profile_dir.join("logs"));
    cfg.diagnostics = diagnostics.sender.clone();
    let (engine, events) = start_with(cfg, identity, adapters, store, env)?;
    let rt = Rt {
        diagnostics,
        engine,
        last_state: Arc::new(Mutex::new(None)),
        perms,
        emit,
        profile_dir,
        sharing,
        selections: Default::default(),
        startup_notices: Default::default(),
    };
    // Salinan untuk thread jembatan (semua bidang berbagi state yang sama).
    let bridge_rt = Rt {
        diagnostics: rt.diagnostics.clone(),
        engine: rt.engine.clone(),
        last_state: rt.last_state.clone(),
        perms: rt.perms.clone(),
        emit: rt.emit.clone(),
        profile_dir: rt.profile_dir.clone(),
        sharing,
        selections: Default::default(),
        startup_notices: Default::default(),
    };
    Ok((
        rt,
        Bridge {
            rt: bridge_rt,
            events,
            hooks: on_state,
            on_prompt: Vec::new(),
            on_notice: Vec::new(),
        },
    ))
}

/// Hentikan engine (melepas lease dan capture). Aman dipanggil berulang.
pub fn shutdown(rt: &Rt) {
    let _ = rt
        .engine
        .call_timeout(EngineCommand::Shutdown, Duration::from_secs(5));
}

/// Keluaran perintah yang tidak kosong (sudah di-trim).
fn command_text(program: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// Nama host tanpa domain (`Mac.lan`, `pc.local` -> `Mac`, `pc`).
fn short_host(raw: &str) -> &str {
    let raw = raw.trim();
    raw.split('.')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(raw)
}

/// Nama komputer; cadangan "Tetituts". macOS: nama komputer pilihan pengguna
/// (`scutil --get ComputerName`, mis. "MacBook Pro Ahmad"), bukan nama host jaringan.
pub fn host_name() -> String {
    #[cfg(target_os = "macos")]
    if let Some(name) = command_text("/usr/sbin/scutil", &["--get", "ComputerName"]) {
        return name;
    }
    ["HOSTNAME", "COMPUTERNAME"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| command_text("hostname", &[]))
        .map(|raw| short_host(&raw).to_string())
        .unwrap_or_else(|| "Tetituts".into())
}

/// `receive_dir` tersimpan di `settings.json` yang akan dipakai engine (aturan
/// `effective_settings` engine: tersimpan dan tidak kosong menang atas bawaan profil).
pub fn saved_receive_dir(settings: Option<Settings>) -> Option<PathBuf> {
    settings
        .map(|s| s.receive_dir)
        .filter(|d| !d.as_os_str().is_empty())
}

/// Periksa folder penerimaan yang benar-benar dipakai engine. Mengembalikan
/// `EngineConfig::receive_dir` dan Notice bila folder itu tidak dapat dipakai. Tidak fatal.
/// - Ada folder tersimpan: hanya folder itu yang diperiksa; bawaan (mis. ~/Downloads, prompt
///   TCC) tidak disentuh dan dikembalikan apa adanya (engine tidak memakainya). Bila rusak,
///   engine tetap memakainya, jadi pesannya "akan gagal", bukan "dimatikan".
/// - Tanpa folder tersimpan: bawaan disiapkan; bila gagal, `receive_dir` kosong (engine
///   mematikan kemampuan terima berkas, kendali tetap jalan).
pub fn receive_or_notice(saved: Option<PathBuf>, default: &Path) -> (PathBuf, Option<String>) {
    let unusable = |dir: &Path, e: io::Error, what: &str| {
        format!(
            "The receive folder {} is unavailable ({:?}). {what}",
            dir.display(),
            e.kind()
        )
    };
    match saved {
        Some(dir) => {
            let notice = crate::store::prepare_receive(&dir).err().map(|e| {
                unusable(
                    &dir,
                    e,
                    "Choose another folder in Settings to receive files.",
                )
            });
            (default.to_path_buf(), notice)
        }
        None if default.as_os_str().is_empty() => (
            PathBuf::new(),
            Some("Choose a destination folder in Settings to receive files.".into()),
        ),
        None => match crate::store::prepare_receive(default) {
            Ok(dir) => (dir, None),
            Err(e) => (
                PathBuf::new(),
                Some(unusable(
                    default,
                    e,
                    "File receiving is disabled. Choose another folder in Settings.",
                )),
            ),
        },
    }
}

/// Folder penerimaan untuk `start`: sama dengan engine, `settings.json` tersimpan menang
/// atas bawaan profil. Lihat [`receive_or_notice`].
#[cfg(test)]
pub fn receive_from_store(store: &FileStore, default: &Path) -> (PathBuf, Option<String>) {
    receive_or_notice(
        saved_receive_dir(store.load().ok().and_then(|p| p.settings)),
        default,
    )
}

/// Kode Notice folder penerimaan (khusus desktop, di luar `api::codes`).
pub const NOTICE_RECEIVE_DIR: &str = "folder_penerimaan";

/// Pesan dialog fatal saat start gagal (identitas di keyring, folder profil, engine).
pub fn fatal_message(detail: &str) -> String {
    format!("Tetituts could not start.\n\n{detail}")
}

/// `EngineConfig` dari profil. `host` = nama komputer; direktori sudah disiapkan pemanggil.
pub fn engine_config(profile: &Profile, host: &str, dirs: &ProfileDirs) -> EngineConfig {
    let name = profile.device_name(host);
    let mut cfg = EngineConfig::new(
        name,
        profile.port,
        profile.name.clone().unwrap_or_default(),
        dirs.receive.clone(),
        dirs.cache.clone(),
    );
    cfg.edge_hold = tetituts::router::EdgeHold::RESPONSIVE;
    cfg.support = crate::support::support_matrix().unwrap_or_default();
    cfg
}

/// Adaptor OS. `ble` selalu `None`; `start` mengisinya lewat [`ble_transport`].
/// `settings` = settings tersimpan; di Linux meneruskan [`want_wayland`].
#[allow(unused_variables)]
pub fn os_adapters(profile: &Profile, settings: Option<&Settings>) -> io::Result<Adapters> {
    let profile_name = profile.name.clone().unwrap_or_default();
    #[cfg(target_os = "macos")]
    let adapters = platform_macos::adapters(&platform_macos::AdapterOpts::new(profile_name));
    #[cfg(target_os = "windows")]
    let adapters = platform_windows::adapters(&platform_windows::AdapterOpts::new(profile_name));
    #[cfg(target_os = "linux")]
    let adapters = platform_linux::adapters(
        &platform_linux::AdapterOpts::new(profile_name).with_wayland(want_wayland(settings)),
    );
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    let adapters: io::Result<Adapters> = Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "This operating system is not supported.",
    ));
    let mut adapters = adapters?;
    adapters.ble = None;
    Ok(adapters)
}

/// Assemble Wayland portals on restart only after the user opts in.
/// The platform also checks the build feature and the active session.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn want_wayland(settings: Option<&Settings>) -> bool {
    settings.is_some_and(|s| s.integrations.wayland)
}

fn desktop_backend(settings: Option<&Settings>) -> DesktopBackend {
    #[cfg(target_os = "linux")]
    let session = match platform_linux::detect_backend_from_env() {
        platform_linux::Backend::Wayland => DesktopSession::Wayland,
        platform_linux::Backend::X11 => DesktopSession::X11,
        platform_linux::Backend::None => DesktopSession::Headless,
    };
    #[cfg(target_os = "macos")]
    let session = DesktopSession::Macos;
    #[cfg(target_os = "windows")]
    let session = DesktopSession::Windows;
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    let session = DesktopSession::Headless;
    DesktopBackend {
        session,
        wayland: session == DesktopSession::Wayland
            && cfg!(all(target_os = "linux", feature = "wayland"))
            && want_wayland(settings),
        ble: want_ble(settings),
    }
}

/// Kode Notice BLE gagal dibuat (khusus desktop, di luar `api::codes`).
pub const NOTICE_BLE: &str = "ble";

/// Saat peluncuran, gunakan BLE hanya bila tersedia di build dan diaktifkan
/// di profil. Perubahan berikutnya diterapkan oleh engine lewat `ble_factory`.
pub fn want_ble(settings: Option<&Settings>) -> bool {
    cfg!(feature = "ble") && settings.is_some_and(|s| s.integrations.ble)
}

/// Bangun transport BLE bila [`want_ble`]; `make` tidak dipanggil bila gerbang tertutup
/// (peran native yang dapat meminta izin dibuat saat pemakaian pertama). Galat
/// bukan fatal: `Err(pesan)` untuk Notice, `ble` tetap `None`.
pub fn ble_transport(
    settings: Option<&Settings>,
    make: impl FnOnce() -> io::Result<Box<dyn tetituts::ports::BleTransport>>,
) -> Result<Option<Box<dyn tetituts::ports::BleTransport>>, String> {
    if !want_ble(settings) {
        return Ok(None);
    }
    make()
        .map(Some)
        .map_err(|_| tetituts::engine::api::EngineError::bluetooth_unavailable().message)
}

/// Titik masuk nyata: direktori profil dari Tauri, identitas dari keyring, adaptor OS
/// (diganti testkit oleh kait uji bila `dev-hooks`), lalu `app.manage(Rt)` dan jembatan.
pub fn start<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    profile: &Profile,
    #[cfg(feature = "dev-hooks")] hooks: &crate::dev_hooks::DevHooksEnv,
) -> Result<(), String> {
    use tauri::{Emitter, Manager};
    let path = app.path();
    let dirs = profile.dirs(
        &path.app_config_dir().map_err(|e| e.to_string())?,
        path.download_dir().ok().as_deref(),
        &path.app_cache_dir().map_err(|e| e.to_string())?,
    );
    crate::profile::private_directory(&dirs.cache).map_err(|e| format!("cache: {:?}", e.kind()))?;
    let store = FileStore::new(&dirs.config).map_err(|e| format!("Storage: {:?}", e.kind()))?;
    let identity = crate::store::keyring_identity(
        &app.config().identifier,
        &profile.keyring_account(),
        &store,
    )?;
    let startup = store.prepare_startup(profile.port).map_err(|e| {
        format!("Could not load or back up this profile. Check the configuration folder and free disk space, then reopen Tetituts.\n\n{e}")
    })?;
    let saved_settings = startup.settings;
    let (receive, receive_notice) =
        receive_or_notice(saved_receive_dir(saved_settings.clone()), &dirs.receive);
    let dirs = ProfileDirs { receive, ..dirs };
    let mut cfg = engine_config(profile, &host_name(), &dirs);
    cfg.desktop = Some(desktop_backend(saved_settings.as_ref()));
    #[cfg(any(windows, target_os = "macos"))]
    let drag_rx = {
        let (tx, rx) = std::sync::mpsc::sync_channel(128);
        cfg.folder_drag = Some(tx);
        rx
    };
    #[cfg(feature = "ble")]
    {
        cfg.ble_factory = Some(platform_ble::transport);
    }
    #[cfg(all(target_os = "linux", feature = "wayland"))]
    if want_wayland(saved_settings.as_ref()) && platform_linux::wayland::available() {
        crate::startup::wayland::attach_input_dialogs(app);
    }
    #[allow(unused_mut)]
    let mut adapters = os_adapters(profile, saved_settings.as_ref())
        .map_err(|e| format!("System adapter: {e}"))?;
    let ble_notice = match ble_transport(saved_settings.as_ref(), || {
        #[cfg(feature = "ble")]
        return platform_ble::transport();
        #[cfg(not(feature = "ble"))]
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }) {
        Ok(ble) => {
            adapters.ble = ble;
            None
        }
        Err(message) => Some(message),
    };
    let mut on_state = vec![incoming_file_notifications(app)];
    #[cfg(feature = "dev-hooks")]
    if let Some(hook) = crate::dev_hooks::install(hooks, &mut adapters, &mut cfg)? {
        on_state.push(hook);
    }
    let handle = app.clone();
    on_state.push(Box::new(move |state| crate::tray::on_state(&handle, state)));
    let emitter = app.clone();
    let emit: Emit = Arc::new(move |name, payload| {
        let _ = emitter.emit(name, payload);
    });
    // ---- TITIK PASANG WS-31 ----
    // Kait berbagi dipasang engine sendiri (TIKET T1, `start_with` saat `hooks` None) dengan
    // settings efektif engine; desktop TIDAK memasang kait kedua. Penanda `Rt::sharing` di
    // `build` mengikuti itu (tes penjaga: it_two_runtimes, caps FILE_* == `Rt::sharing`).
    let mut env = EngineEnv::default();
    env.net.bluetooth_control_only = std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--bluetooth-control");
    env.net.background_lan =
        !env.net.bluetooth_control_only && !crate::cmd_net::discovery_env_disabled();
    let (rt, bridge) = build(Parts {
        cfg,
        identity,
        adapters,
        store: Box::new(store),
        env,
        emit,
        profile_dir: dirs.config.clone(),
        on_state,
    })
    .map_err(|e| format!("Could not start the engine: {e}"))?;
    rt.startup_notices
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extend(startup.notices);
    if saved_settings.as_ref().is_some_and(|s| {
        !desktop_backend(Some(s))
            .session
            .supports_return_chord(&s.chord)
    }) {
        rt.startup_notices.lock().unwrap_or_else(|e| e.into_inner()).push((
            "shortcut_reset",
            "Your saved return shortcut is unavailable in this session. Using Ctrl + Alt/Option + Shift + Escape. Choose a replacement in Settings.".into(),
        ));
    }
    if let Some(message) = receive_notice {
        rt.startup_notices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((NOTICE_RECEIVE_DIR, message));
    }
    if let Some(message) = ble_notice {
        rt.startup_notices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((NOTICE_BLE, message));
    }
    #[cfg(any(windows, target_os = "macos"))]
    let bridge = {
        let mut bridge = bridge;
        match crate::edge_send::install(app, &rt, drag_rx) {
            Ok(hook) => bridge.hooks.push(hook),
            Err(err) => rt
                .startup_notices
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((
                    "edge_send_failed",
                    format!("Screen edge transfer unavailable: {err}"),
                )),
        }
        bridge
    };
    app.manage(crate::tray::AppSyncState::default());
    let notice_app = app.clone();
    let mut last_pointer_alert = None;
    bridge
        .on_pairing_prompt(crate::tray::main_prompt_hook(app))
        .on_notice(Box::new(move |kind, message| {
            if is_pointer_notice(kind) {
                use tauri_plugin_notification::NotificationExt;
                let interrupted = kind == "remote_button_interrupted";
                let visible = notice_app
                    .get_webview_window(crate::tray::MAIN_LABEL)
                    .is_some_and(|w| {
                        w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false)
                            && (!interrupted || w.is_focused().unwrap_or(false))
                    });
                // Each interrupted drag ends a lease. An earlier alert about
                // that connection must not hide the local recovery step.
                // Edge failures already have a per-segment cooldown.
                let mut independent_alert = None;
                if pointer_alert(
                    kind,
                    visible,
                    if interrupted || kind == "edge_failed" {
                        &mut independent_alert
                    } else {
                        &mut last_pointer_alert
                    },
                    std::time::Instant::now(),
                ) {
                    // Only edge_failed consists entirely of fixed, privacy-safe text.
                    // Other notice payloads must never be echoed to the lock screen.
                    let body = match kind {
                        "edge_failed" => message,
                        "remote_button_interrupted" => {
                            "If a drag is stuck, release the mouse buttons and move the pointer on this computer."
                        }
                        "lease_berakhir" => {
                            "Control ended. Open Tetituts to check the connection."
                        }
                        _ => "Could not switch computers. Open Tetituts and check the destination.",
                    };
                    if notice_app
                        .notification()
                        .builder()
                        .title("Tetituts")
                        .extra("pointer", true)
                        .body(body)
                        .show()
                        .is_err()
                    {
                        eprintln!("Tetituts: pointer notification unavailable");
                    }
                }
            }
            if kind == "identify" {
                let h = notice_app.clone();
                let msg = message.to_string();
                std::thread::spawn(move || {
                    let model = h
                        .try_state::<Rt>()
                        .and_then(|rt| crate::identify::local_monitors(&rt).ok())
                        .unwrap_or_default();
                    let h2 = h.clone();
                    let _ = h.run_on_main_thread(move || {
                        crate::identify::show_from_notice(&h2, &model, &msg);
                    });
                });
            }
        }))
        .spawn()
        .map_err(|e| format!("thread jembatan event: {e}"))?;
    // `Rt` dikelola hanya bila jembatan hidup (penjaga `RunEvent::Reopen` di main.rs).
    // `Bridge` memegang salinan `Rt` sendiri; `tray::on_state` memeriksa `TrayCtl`.
    app.manage(rt);
    Ok(())
}

fn is_pointer_notice(code: &str) -> bool {
    matches!(
        code,
        "edge_failed" | "fokus_tidak_tersedia" | "lease_berakhir" | "remote_button_interrupted"
    )
}

fn pointer_alert(
    code: &str,
    visible: bool,
    last: &mut Option<std::time::Instant>,
    now: std::time::Instant,
) -> bool {
    if visible
        || !is_pointer_notice(code)
        || last.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(4))
    {
        return false;
    }
    *last = Some(now);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_alerts_only_when_hidden_and_rate_limited() {
        let now = std::time::Instant::now();
        for code in [
            "edge_failed",
            "fokus_tidak_tersedia",
            "lease_berakhir",
            "remote_button_interrupted",
        ] {
            let mut last = None;
            assert!(!pointer_alert(code, true, &mut last, now));
            assert!(!pointer_alert("identify", false, &mut last, now));
            assert!(pointer_alert(code, false, &mut last, now));
            assert!(!pointer_alert(
                code,
                false,
                &mut last,
                now + Duration::from_secs(2)
            ));
            assert!(pointer_alert(
                code,
                false,
                &mut last,
                now + Duration::from_secs(4)
            ));
        }
    }

    fn dirs() -> ProfileDirs {
        ProfileDirs {
            config: "/c".into(),
            receive: "/r".into(),
            cache: "/k".into(),
        }
    }

    #[test]
    fn engine_config_follows_the_profile() {
        let p = crate::profile::parse_args([
            "--profile".into(),
            "Uji".into(),
            "--port".into(),
            "24900".into(),
        ])
        .unwrap();
        let cfg = engine_config(&p, "Mac", &dirs());
        assert_eq!(cfg.edge_hold, tetituts::router::EdgeHold::RESPONSIVE);
        assert_eq!(cfg.name, "Mac (uji)");
        assert_eq!((cfg.port, cfg.profile.as_str()), (24900, "uji"));
        assert_eq!(cfg.receive_dir, std::path::PathBuf::from("/r"));
        assert!(!cfg.controller, "pengendali mati secara bawaan (K-7)");
        assert!(!cfg.support.is_empty(), "matriks dukungan disematkan");
        let default = engine_config(&Profile::default(), "Mac", &dirs());
        assert_eq!(
            (default.name.as_str(), default.profile.as_str()),
            ("Mac", "")
        );
    }

    #[test]
    fn device_name_is_clipped_to_the_protocol_limit() {
        let long = "x".repeat(200);
        let cfg = engine_config(&Profile::default(), &long, &dirs());
        assert_eq!(cfg.name.len(), tetituts::proto::MAX_NAME_BYTES);
        let profile = crate::profile::parse_args(["--profile".into(), "uji".into()]).unwrap();
        let cfg = engine_config(&profile, &"室".repeat(100), &dirs());
        assert_eq!(cfg.name, format!("{} (uji)", "室".repeat(19)));
    }

    #[test]
    fn native_offer_alerts_follow_window_and_transfer_state() {
        use tetituts::engine::api::{TransferDirection, TransferState};
        let mut state: AppState = crate::testkit::fixture_state();
        let mut transfer = state.transfers[0].clone();
        let peer = state.peers[0].clone();
        transfer.peer = peer.id;
        transfer.direction = TransferDirection::Receive;
        transfer.state = TransferState::Offered;
        transfer.origin = None;
        let offer = tetituts::engine::api::hexid::encode(&transfer.offer);
        let mut prev = HashSet::new();
        let mut alerts = Vec::new();
        let mut update = |s: &AppState, window| {
            notify_new_offers(
                s,
                &mut prev,
                || window,
                |id, title, body| {
                    assert_eq!(title, "Incoming file transfer");
                    assert_eq!(body, "Open Tetituts to review the offer.");
                    alerts.push(id);
                    true
                },
                || panic!("unexpected fallback"),
            );

            std::mem::take(&mut alerts)
        };
        for window in [
            (false, false, false),
            (true, false, false),
            (true, true, true),
        ] {
            state.transfers.clear();
            update(&state, Some(window));
            state.transfers.push(transfer.clone());
            assert_eq!(update(&state, Some(window)), vec![offer.clone()]);
            assert!(update(&state, Some(window)).is_empty());
        }
        for (dir, status) in [
            (TransferDirection::Send, TransferState::Offered),
            (TransferDirection::Receive, TransferState::Running),
        ] {
            state.transfers[0].direction = dir;
            state.transfers[0].state = status;
            assert!(update(&state, Some((false, false, false))).is_empty());
        }
        state.transfers[0] = transfer.clone();
        assert!(update(&state, Some((true, true, false))).is_empty());
        assert!(update(&state, Some((false, false, false))).is_empty());
        state.transfers[0].offer = [8; 16];
        state.transfers.push(transfer.clone());
        state.transfers[1].offer = [9; 16];
        assert_eq!(
            update(&state, Some((false, false, false))),
            vec!["08".repeat(16), "09".repeat(16)]
        );
        state.transfers[0].offer = [10; 16];
        assert!(update(&state, None).is_empty());
        let mut fallback = 0;
        let mut previous = HashSet::new();
        for _ in 0..2 {
            notify_new_offers(
                &state,
                &mut previous,
                || Some((false, false, false)),
                |_, _, _| false,
                || fallback += 1,
            );
        }
        assert_eq!(fallback, 2, "one fallback per new offer");
    }

    #[test]
    fn a_conflict_after_an_offer_gets_one_private_actionable_notification() {
        use tetituts::engine::api::{TransferDirection, TransferState};
        let mut state: AppState = crate::testkit::fixture_state();
        state.transfers.truncate(1);
        state.transfers[0].direction = TransferDirection::Receive;
        let id = tetituts::engine::api::hexid::encode(&state.transfers[0].offer);
        let mut previous = HashSet::new();
        let mut titles = Vec::new();
        let conflict = TransferState::Conflict {
            entries: vec!["private.pdf".into()],
        };
        for phase in [TransferState::Offered, conflict.clone(), conflict] {
            state.transfers[0].state = phase;
            notify_new_offers(
                &state,
                &mut previous,
                || Some((false, false, false)),
                |offer, title, body| {
                    assert_eq!(offer, id);
                    assert!(!body.contains("private.pdf"));
                    titles.push(title.to_owned());
                    true
                },
                || panic!("unexpected fallback"),
            );
        }
        assert_eq!(
            titles,
            ["Incoming file transfer", "File names need your attention"]
        );
    }

    #[test]
    fn pairing_prompt_runs_the_show_hook_before_forwarding() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let events = Arc::new(Mutex::new(Vec::new()));
        let rec = events.clone();
        let rt = Rt {
            engine: tetituts::engine::api::EngineHandle::disconnected(),
            last_state: Default::default(),
            perms: SharedPerms::new(Box::new(tetituts::testkit::GrantedPermissions::new())),
            emit: Arc::new(move |name, _| rec.lock().unwrap().push(name.to_string())),
            profile_dir: Default::default(),
            sharing: false,
            selections: Default::default(),
            diagnostics: Default::default(),
            startup_notices: Default::default(),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let shown = Arc::new(AtomicUsize::new(0));
        let count = shown.clone();
        let bridge = Bridge {
            rt,
            events: rx,
            hooks: Vec::new(),
            on_prompt: Vec::new(),
            on_notice: Vec::new(),
        }
        .on_pairing_prompt(Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        tx.send(EngineEvent::PairingResult {
            attempt: 1,
            ok: false,
            peer: None,
            why: None,
        })
        .unwrap();
        tx.send(EngineEvent::PairingPrompt {
            attempt: 2,
            name: "B".into(),
            code: "123456".into(),
            fingerprint: "ab".into(),
            initiator: false,
            supports_requests: true,
        })
        .unwrap();
        tx.send(EngineEvent::PairingReview {
            attempt: 2,
            request: None,
        })
        .unwrap();
        drop(tx);
        bridge.spawn().unwrap().join().unwrap();
        assert_eq!(shown.load(Ordering::SeqCst), 1, "hanya PairingPrompt");
        assert_eq!(*events.lock().unwrap(), vec![EV_PAIRING; 3]);
    }

    #[test]
    fn short_host_drops_the_network_domain() {
        assert_eq!(short_host("Mac.lan\n"), "Mac");
        assert_eq!(short_host("pc.local"), "pc");
        assert_eq!(short_host("DESKTOP-1"), "DESKTOP-1");
        assert_eq!(short_host(".x"), ".x");
    }

    #[test]
    fn saved_receive_dir_follows_the_engine_rule() {
        let mut s = Settings::secure_defaults("A", 24832, "/simpan".into());
        assert_eq!(saved_receive_dir(Some(s.clone())), Some("/simpan".into()));
        s.receive_dir = PathBuf::new();
        assert_eq!(saved_receive_dir(Some(s)), None, "kosong = bawaan profil");
        assert_eq!(saved_receive_dir(None), None, "belum ada settings.json");
    }

    /// C-2 (review-WS-40-ulang-2, mutan M5): `start` memeriksa folder dari settings.json,
    /// bukan bawaan profil.
    #[cfg(unix)]
    #[test]
    fn start_checks_the_saved_receive_dir_from_the_store() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let store = FileStore::new(d.path().join("config")).unwrap();
        let default = d.path().join("bawaan");
        let fresh = receive_from_store(&store, &default);
        assert_eq!(fresh.1, None, "tanpa settings.json: bawaan disiapkan");
        let locked = d.path().join("terkunci");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        let saved = locked.join("pilihan");
        store
            .save_settings(&Settings::secure_defaults("A", 24832, saved.clone()))
            .unwrap();
        let (dir, notice) = receive_from_store(&store, &default);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            dir, default,
            "cfg tetap bawaan; engine memakai folder tersimpan"
        );
        let notice = notice.expect("folder tersimpan rusak = Notice");
        assert!(notice.contains(&saved.display().to_string()), "{notice}");
    }

    #[test]
    fn missing_system_downloads_uses_saved_receive_folder_or_requests_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileStore::new(dir.path().join("config")).unwrap();
        let missing = Path::new("");
        let (default, notice) = receive_from_store(&store, missing);
        assert!(default.as_os_str().is_empty());
        assert!(notice
            .unwrap()
            .contains("Choose a destination folder in Settings"));

        let selected = dir.path().join("selected");
        store
            .save_settings(&Settings::secure_defaults("A", 24832, selected.clone()))
            .unwrap();
        assert_eq!(receive_from_store(&store, missing), (PathBuf::new(), None));
        assert!(selected.is_dir());
        assert_eq!(
            saved_receive_dir(store.load().unwrap().settings),
            Some(selected)
        );
    }

    #[cfg(unix)]
    #[test]
    fn unusable_receive_dir_is_not_fatal_and_explains_itself() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let locked = d.path().join("terkunci");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        let bad = locked.join("Tetituts-b");
        let healthy = d.path().join("pilihan");
        let no_saved = receive_or_notice(None, &bad);
        let saved_bad = receive_or_notice(Some(bad.clone()), &healthy);
        let default_untouched = !healthy.exists();
        let saved_ok = receive_or_notice(Some(healthy.clone()), &bad);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();

        // Tanpa folder tersimpan: bawaan rusak -> kosong (terima berkas mati) + Notice.
        assert_eq!(no_saved.0, PathBuf::new());
        assert!(no_saved.1.unwrap().contains("disabled"));
        // Folder tersimpan rusak: engine tetap memakainya -> "akan gagal", bukan "dimatikan";
        // bawaan tidak disentuh.
        let msg = saved_bad.1.unwrap();
        assert!(
            msg.contains("Choose another folder in Settings") && msg.contains("Tetituts-b"),
            "{msg}"
        );
        assert!(!msg.contains("disabled"), "{msg}");
        assert_eq!(saved_bad.0, healthy);
        assert!(
            default_untouched,
            "bawaan tidak boleh disentuh bila ada folder tersimpan"
        );
        // Folder tersimpan sehat, bawaan (mis. ~/Downloads ditolak TCC) rusak: tanpa Notice palsu.
        assert!(saved_ok.1.is_none(), "{:?}", saved_ok.1);
        assert_eq!(
            saved_ok.0, bad,
            "cfg.receive_dir bawaan tidak dipakai engine"
        );
        // Bawaan sehat tanpa folder tersimpan: disiapkan.
        let (ok, none) = receive_or_notice(None, &d.path().join("masuk"));
        assert!(ok.is_dir() && none.is_none());
    }

    #[test]
    fn startup_error_keeps_the_specific_remedy_without_unrelated_credential_advice() {
        let detail = "This profile is already open. Quit the other instance and try again.";
        assert_eq!(
            fatal_message(detail),
            format!("Tetituts could not start.\n\n{detail}")
        );
    }

    /// Nama perangkat macOS = nama komputer pilihan pengguna, lewat jalur absolut (bukan PATH).
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_device_name_is_the_computer_name() {
        let Some(name) = command_text("/usr/sbin/scutil", &["--get", "ComputerName"]) else {
            return; // ComputerName belum diatur di mesin ini
        };
        assert_eq!(host_name(), name);
    }

    #[test]
    fn host_name_is_never_empty() {
        assert!(!host_name().is_empty());
    }

    #[test]
    fn os_adapters_have_no_ble_and_do_not_fail() {
        // Tidak memanggil engine; hanya merakit adaptor OS (komponen nol bila izin hilang).
        let adapters = os_adapters(&Profile::default(), None).expect("adaptor OS");
        assert!(adapters.ble.is_none());
    }

    #[test]
    fn wayland_follows_the_saved_flag() {
        let mut s = Settings::default();
        assert!(!want_wayland(None) && !want_wayland(Some(&s)));
        s.integrations.wayland = true;
        assert!(want_wayland(Some(&s)));
    }

    fn settings(ble: bool) -> Settings {
        let mut s = Settings::default();
        s.integrations.ble = ble;
        s
    }

    #[test]
    fn ble_gate_needs_feature_and_flag() {
        use std::cell::Cell;
        let called = Cell::new(0);
        let make = || {
            called.set(called.get() + 1);
            Err(io::Error::other("tiruan"))
        };
        assert!(!want_ble(None) && !want_ble(Some(&settings(false))));
        assert!(ble_transport(None, make).unwrap().is_none());
        assert!(ble_transport(Some(&settings(false)), make)
            .unwrap()
            .is_none());
        assert_eq!(
            called.get(),
            0,
            "gerbang tertutup: konstruktor tidak dipanggil"
        );
        let on = ble_transport(Some(&settings(true)), make);
        if cfg!(feature = "ble") {
            assert!(want_ble(Some(&settings(true))));
            assert_eq!(called.get(), 1);
            let message = on.err().expect("galat");
            assert!(message.contains("Find computers"));
            assert!(!message.contains("tiruan"));
        } else {
            assert!(!want_ble(Some(&settings(true))), "fitur mati: selalu None");
            assert!(on.unwrap().is_none());
            assert_eq!(called.get(), 0);
        }
    }
}
