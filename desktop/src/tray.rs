//! Ikon dan menu tray, pintasan global ambil alih, dan autostart.
//!
//! Keputusan:
//! - Pintasan global Ambil alih: plan hanya menyebut "pintasan global" tanpa tuts. Dipakai
//!   `settings.chord` (chord darurat "kembali ke lokal", Q-5) karena maknanya sama: merebut komputer
//!   ini kembali. Terdaftar hanya selama `controlled_by` ada.
//! - Jendela pemasangan 60 detik ditutup engine sendiri (`PairingView.open_until`); tray tidak
//!   memasang timer `ClosePairing`.
//! - Ikon tray mengikuti brand guide 3.2 (`docs/brand`): di bawah 24 px detail kaca ikon aplikasi
//!   hilang, jadi tray memakai tanda datar. Empat keadaan (`TrayGlyph`) dibedakan oleh BENTUK di
//!   samping tanda, bukan warna. macOS memakai gambar template satu warna yang diwarnai ulang oleh
//!   menu bar; Windows dan Linux memakai ubin kecil berwarna (tray di sana tidak punya template).

use crate::app_rt::Rt;
use std::sync::Mutex;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_global_shortcut::{GlobalShortcut, ShortcutState};
use tetituts::engine::api::{AppState, BroadcastModeView, Chord, EngineCommand, FocusMode, Theme};
use tetituts::proto::{DeviceId, FocusTarget};

pub const TRAY_ID: &str = "main";
pub(crate) const MAIN_LABEL: &str = "main";

const ID_DIAGNOSTICS: &str = "copy_diagnostics";
const ID_SHOW: &str = "show";
const ID_RECOVER: &str = "recover";
const ID_PAIR: &str = "pair";
const ID_PAUSE: &str = "pause";
const ID_QUIT: &str = "quit";
const LOCAL_LABEL: &str = "Return to this computer";

// ---------------------------------------------------------------- logika murni

/// Keadaan yang digambar ikon tray. Urutan prioritas ada di [`glyph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayGlyph {
    /// Tidak ada perangkat terhubung: tanda diredupkan.
    Idle,
    /// Setidaknya satu tautan hidup.
    Connected,
    /// The mouse and keyboard are active on another device, indicated by an extra dot.
    Controlling,
    /// Berbagi dijeda: tambahan dua batang.
    Paused,
}

/// Kendali aktif selalu terlihat, termasuk saat hanya papan klip dijeda.
pub fn glyph(state: &AppState) -> TrayGlyph {
    if state.focus.mode != FocusMode::Local
        || state.controlled_by.is_some()
        || !state.shared_controllers.is_empty()
    {
        TrayGlyph::Controlling
    } else if state.clipboard.paused {
        TrayGlyph::Paused
    } else if state.peers.iter().any(|p| p.online) {
        TrayGlyph::Connected
    } else {
        TrayGlyph::Idle
    }
}

/// Gambar ikon tray untuk satu keadaan; aset dibuat dari `docs/brand/logo` (lihat `docs/brand/src`).
pub fn tray_image(glyph: TrayGlyph) -> Image<'static> {
    #[cfg(target_os = "macos")]
    {
        match glyph {
            TrayGlyph::Idle => tauri::include_image!("icons/tray/template-idle.png"),
            TrayGlyph::Connected => tauri::include_image!("icons/tray/template-connected.png"),
            TrayGlyph::Controlling => tauri::include_image!("icons/tray/template-controlling.png"),
            TrayGlyph::Paused => tauri::include_image!("icons/tray/template-paused.png"),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        match glyph {
            TrayGlyph::Idle => tauri::include_image!("icons/tray/color-idle.png"),
            TrayGlyph::Connected => tauri::include_image!("icons/tray/color-connected.png"),
            TrayGlyph::Controlling => tauri::include_image!("icons/tray/color-controlling.png"),
            TrayGlyph::Paused => tauri::include_image!("icons/tray/color-paused.png"),
        }
    }
}

/// Tampilan tray yang diturunkan dari `AppState`; hanya perubahan yang menyentuh menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayView {
    pub status: String,
    pub glyph: TrayGlyph,
    recovery: Option<Recovery>,
    pub pairing_label: &'static str,
    pub pairing_enabled: bool,
    pub pause_checked: bool,
}

// Match the shell's device label for duplicate names, including peers that
// appear again in the controller roster. Extend the ID prefix on collisions.
fn peer_name(state: &AppState, id: &DeviceId) -> String {
    let devices = std::iter::once((&state.me.id, state.me.name.as_str()))
        .chain(state.peers.iter().map(|p| (&p.id, p.name.as_str())))
        .chain(state.roster.iter().map(|p| (&p.id, p.name.as_str())));
    let Some((_, name)) = devices.clone().find(|(other, _)| *other == id) else {
        return "another computer".into();
    };
    fn display_name(s: &str) -> &str {
        match s.trim() {
            "" => "Unnamed computer",
            name => name,
        }
    }
    let name = display_name(name);
    let key = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let target = key(name);
    let others = devices.filter(|(other, _)| *other != id);
    if !others.clone().any(|(_, s)| key(display_name(s)) == target) {
        return name.into();
    }
    let mut len = 4;
    while len < id.len() && others.clone().any(|(other, _)| other[..len] == id[..len]) {
        len += 2;
    }
    format!(
        "{name} · ID {}",
        tetituts::layout_doc::hexid::encode(&id[..len])
    )
}

fn offline(state: &AppState, id: &DeviceId) -> bool {
    state.peers.iter().any(|p| p.id == *id && !p.online)
}

pub fn status_text(state: &AppState) -> String {
    if state.session_blocked {
        return "Remote input and clipboard sharing paused until the desktop is active and unlocked".into();
    }
    if !state.shared_controllers.is_empty() {
        let mut names = state
            .shared_controllers
            .iter()
            .map(|p| peer_name(state, &p.device))
            .collect::<Vec<_>>();
        if let Some(by) = state.controlled_by {
            if !state.shared_controllers.iter().any(|p| p.device == by.peer) {
                names.push(peer_name(state, &by.peer));
            }
        }
        return format!("Receiving input from {}", names.join(", "));
    }
    if let Some(by) = &state.controlled_by {
        let prefix = if by.broadcast {
            "Receiving a broadcast from"
        } else {
            "Controlled by"
        };
        return format!("{prefix} {}", peer_name(state, &by.peer));
    }
    if let Some(holder) = &state.pointer_on {
        return if *holder == state.me.id {
            "Pointer is on this computer".to_string()
        } else if offline(state, holder) {
            "Pointer location unknown".into()
        } else {
            format!("Pointer is on {}", peer_name(state, holder))
        };
    }
    match state.focus.mode {
        FocusMode::Remote => {
            return match state.focus.peer {
                Some(id) if !offline(state, &id) => {
                    format!("Controlling {}", peer_name(state, &id))
                }
                _ => "Control destination unavailable".into(),
            }
        }
        FocusMode::Broadcast => {
            let n = state
                .focus
                .members
                .iter()
                .flatten()
                .filter(|m| !offline(state, &m.peer) && !state.focus.evicted.contains(&m.peer))
                .count();
            let input = match state.focus.broadcast_mode {
                Some(BroadcastModeView::Keyboard) => " · Keyboard",
                Some(BroadcastModeView::Pointer) => " · Mouse",
                Some(BroadcastModeView::Both) => " · Mouse & keyboard",
                None => "",
            };
            return match n {
                0 => format!("Starting Broadcast{input}"),
                1 => format!("Broadcasting to 1 computer{input}"),
                _ => format!("Broadcasting to {n} computers{input}"),
            };
        }
        FocusMode::Local if state.settings.shared_pointer && !cfg!(target_os = "linux") => {
            return "Pointer location unknown".into()
        }
        FocusMode::Local => {}
    }
    match state.peers.iter().filter(|p| p.online).count() {
        0 => "Not connected".to_string(),
        1 => "Connected to 1 computer".to_string(),
        n => format!("Connected to {n} computers"),
    }
}

// One menu item. Its label and command must describe the same operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recovery {
    TakeBack,
    BringPointer,
    ReturnLocal,
    StopBroadcast,
}

impl Recovery {
    fn label(self) -> &'static str {
        match self {
            Self::TakeBack => "Take back control",
            Self::BringPointer => "Bring pointer here",
            Self::ReturnLocal => LOCAL_LABEL,
            Self::StopBroadcast => "Stop Broadcast",
        }
    }

    fn command(self) -> EngineCommand {
        match self {
            Self::TakeBack => EngineCommand::TakeOver,
            Self::BringPointer | Self::ReturnLocal => EngineCommand::Focus(FocusTarget::Local),
            Self::StopBroadcast => EngineCommand::BroadcastStop,
        }
    }
}

// The webview may have no snapshot after a listener or initial read failure.
// Use the same native state as the tray. Acknowledging a request does not
// confirm the next engine state, and the renderer cannot select a destination.
#[tauri::command(async)]
pub fn recover_control(
    rt: tauri::State<'_, Rt>,
) -> Result<bool, tetituts::engine::api::EngineError> {
    let Some(action) = rt
        .read_state(recovery)
        .ok_or_else(crate::ipc::state_unavailable)?
    else {
        return Ok(false);
    };
    rt.done(action.command())?;
    Ok(true)
}

fn recovery(state: &AppState) -> Option<Recovery> {
    if state.controlled_by.is_some() || !state.shared_controllers.is_empty() {
        return Some(Recovery::TakeBack);
    }
    if let Some(holder) = state.pointer_on {
        return (holder != state.me.id).then_some(Recovery::BringPointer);
    }
    match state.focus.mode {
        FocusMode::Remote => Some(Recovery::ReturnLocal),
        FocusMode::Broadcast => Some(Recovery::StopBroadcast),
        FocusMode::Local => None,
    }
}

const CONNECT: &str = "Connect a computer";

fn can_open_pairing(state: &AppState) -> bool {
    state.me.listening && state.pairing.open_until.is_none() && !state.pairing.awaiting_decision
}

fn pair_label(state: &AppState) -> &'static str {
    if state.pairing.awaiting_decision {
        "Pairing in progress"
    } else if state.pairing.open_until.is_some() {
        "Accepting requests"
    } else {
        CONNECT
    }
}

pub fn view(state: &AppState) -> TrayView {
    TrayView {
        status: status_text(state),
        glyph: glyph(state),
        recovery: recovery(state),
        pairing_label: pair_label(state),
        pairing_enabled: can_open_pairing(state),
        pause_checked: state.clipboard.paused,
    }
}

/// Akselerator untuk plugin global-shortcut (`Control+Alt+Shift+Escape`); `None` bila chord tak sah.
/// Nama tuts `Chord::key` (KeyA, Digit1, F5, Escape, ...) dipahami parser plugin apa adanya.
pub fn chord_accelerator(chord: &Chord) -> Option<String> {
    if !chord.is_valid() {
        return None;
    }
    let mut parts = Vec::new();
    if chord.ctrl {
        parts.push("Control");
    }
    if chord.alt {
        parts.push("Alt");
    }
    if chord.shift {
        parts.push("Shift");
    }
    if chord.meta {
        parts.push("Super");
    }
    parts.push(chord.key.as_str());
    Some(parts.join("+"))
}

/// Pintasan yang harus aktif untuk state ini: hanya saat perangkat ini dikendalikan.
/// Tutsnya = `settings.chord` perangkat INI (keputusan konduktor). Efek samping yang diterima:
/// bila chord pengendali berbeda dari chord tujuan, menekan chord tujuan di keyboard
/// pengendali ikut diinjeksikan ke tujuan dan memicu Ambil alih di sana.
pub fn desired_shortcut(state: &AppState) -> Option<String> {
    if state.controlled_by.is_none() && state.shared_controllers.is_empty() {
        return None;
    }
    // The Linux global shortcut plugin uses an X11 grab. On a native
    // Wayland seat it can report success even without an X server. The
    // focused workspace handles the receiver chord on that seat.
    if state
        .backends
        .is_some_and(|b| b.desktop.session == tetituts::engine::api::DesktopSession::Wayland)
    {
        return None;
    }
    chord_accelerator(&state.settings.chord)
}

// ---------------------------------------------------------------- tray

/// Keadaan sinkronisasi shell yang terpisah dari ikon tray agar autostart
/// dan pintasan global tetap berjalan meski tray OS tidak tersedia.
#[derive(Default)]
pub struct AppSyncState {
    autostart: Mutex<LoginSync>,
    shortcut: Mutex<ShortcutRegistration>,
    theme: Mutex<Theme>,
}

struct TrayCtl<R: Runtime> {
    status: MenuItem<R>,
    recover: MenuItem<R>,
    pair: MenuItem<R>,
    pause: CheckMenuItem<R>,
    last: Mutex<Option<TrayView>>,
    last_glyph: Mutex<Option<TrayGlyph>>,
}

#[cfg(target_os = "linux")]
fn has_tray_host() -> bool {
    platform_linux::session::has_tray_host(platform_linux::detect_backend_from_env())
}

#[cfg(target_os = "linux")]
fn load_indicator() -> std::io::Result<libloading::Library> {
    // libappindicator-sys 0.10 panics when all four names fail. Keep the
    // library loaded through tray creation, when GTK takes its own reference.
    for name in [
        "libayatana-appindicator3.so.1",
        "libappindicator3.so.1",
        "libayatana-appindicator3.so",
        "libappindicator3.so",
    ] {
        // SAFETY: Only the same fixed system libraries as libappindicator-sys,
        // on GTK's initialized main thread. No symbol or pointer escapes.
        if let Ok(lib) = unsafe { libloading::Library::new(name) } {
            return Ok(lib);
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "The desktop does not have an AppIndicator library.",
    ))
}

pub fn can_reopen<R: Runtime>(app: &AppHandle<R>) -> bool {
    if app.tray_by_id(TRAY_ID).is_none() {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        has_tray_host()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

pub fn install<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    #[cfg(target_os = "linux")]
    if !has_tray_host() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "No system tray host is available.",
        )
        .into());
    }
    #[cfg(target_os = "linux")]
    let _indicator = load_indicator()?;
    let status = MenuItem::with_id(app, "status", "Not connected", false, None::<&str>)?;
    let title = crate::app_title(&app.config().identifier);
    let show = MenuItem::with_id(app, ID_SHOW, format!("Open {title}"), true, None::<&str>)?;
    let recover = MenuItem::with_id(app, ID_RECOVER, LOCAL_LABEL, false, None::<&str>)?;
    let pair = MenuItem::with_id(app, ID_PAIR, CONNECT, true, None::<&str>)?;
    // Tanpa kait berbagi menu jeda nonaktif: sama dengan penjaga perintah berbagi.
    let sharing = app.try_state::<Rt>().is_some_and(|rt| rt.sharing);
    let pause = CheckMenuItem::with_id(
        app,
        ID_PAUSE,
        "Pause clipboard sharing",
        sharing,
        false,
        None::<&str>,
    )?;
    let diagnostics =
        MenuItem::with_id(app, ID_DIAGNOSTICS, "Copy diagnostics", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, ID_QUIT, "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &status,
            &PredefinedMenuItem::separator(app)?,
            &show,
            &recover,
            &pair,
            &pause,
            &diagnostics,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    // `icon_templated` = `icon` di Windows/Linux; di macOS gambar dipakai sebagai template.
    let builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(title)
        .icon_templated(tray_image(TrayGlyph::Idle))
        .menu(&menu)
        .show_menu_on_left_click(!cfg!(target_os = "windows"))
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()));
    #[cfg(target_os = "windows")]
    let builder = builder.on_tray_icon_event(|tray, event| {
        use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
        if matches!(
            event,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
        ) {
            show_main(tray.app_handle(), Raise::User);
        }
    });
    builder.build(app)?;
    if app.try_state::<AppSyncState>().is_none() {
        app.manage(AppSyncState::default());
    }
    app.manage(TrayCtl {
        status,
        recover,
        pair,
        pause,
        last: Mutex::new(None),
        last_glyph: Mutex::new(None),
    });
    if let Some(state) = app.try_state::<Rt>().and_then(|rt| rt.state()) {
        on_state(app, &state);
    }
    Ok(())
}

pub fn on_state<R: Runtime>(app: &AppHandle<R>, state: &AppState) {
    if let Some(sync) = app.try_state::<AppSyncState>() {
        apply_theme(app, &sync, state.settings.theme);
        let _ = apply_autostart(app, &sync, state, false);
        apply_shortcut(app, &sync, state);
    }
    let Some(ctl) = app.try_state::<TrayCtl<R>>() else {
        return;
    };
    let v = view(state);
    let changed = {
        let mut last = ctl.last.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref() == Some(&v) {
            false
        } else {
            *last = Some(v.clone());
            true
        }
    };
    if changed {
        let handle = app.clone();
        if let Err(e) = app.run_on_main_thread(move || apply_view(&handle, &v)) {
            eprintln!("Tetituts: could not update the system tray: {e}");
        }
    }
}

/// Thread utama: teks/aktif/centang menu, tooltip, dan ikon (hanya bila glyph berubah).
fn apply_view<R: Runtime>(app: &AppHandle<R>, v: &TrayView) {
    if let Some(ctl) = app.try_state::<TrayCtl<R>>() {
        let log = |what: &str, r: tauri::Result<()>| {
            if let Err(e) = r {
                eprintln!("Tetituts: could not update tray item {what}: {e}");
            }
        };
        log("status", ctl.status.set_text(&v.status));
        log(
            "recovery action",
            ctl.recover
                .set_text(v.recovery.map_or(LOCAL_LABEL, Recovery::label)),
        );
        log(
            "recovery action",
            ctl.recover.set_enabled(v.recovery.is_some()),
        );
        log("pairing", ctl.pair.set_text(v.pairing_label));
        log("pairing", ctl.pair.set_enabled(v.pairing_enabled));
        log("pause", ctl.pause.set_checked(v.pause_checked));
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let title = crate::app_title(&app.config().identifier);
        let _ = tray.set_tooltip(Some(format!("{title}: {}", v.status)));
        let glyph_changed = app.try_state::<TrayCtl<R>>().is_none_or(|ctl| {
            let mut lg = ctl.last_glyph.lock().unwrap_or_else(|e| e.into_inner());
            if *lg == Some(v.glyph) {
                false
            } else {
                *lg = Some(v.glyph);
                true
            }
        });
        if glyph_changed {
            if let Err(e) = tray.set_icon_templated(Some(tray_image(v.glyph))) {
                eprintln!("Tetituts: could not update the system tray icon: {e}");
            }
        }
    }
}

/// One OS entry launches the default profile without command-line arguments.
/// Changes in a named profile must never touch that entry.
#[derive(Default)]
struct LoginSync {
    applied: Option<bool>,
    retry: Option<(bool, std::time::Instant)>,
    failure: Option<std::io::ErrorKind>,
    ui_ready: bool,
    reported: bool,
}

impl LoginSync {
    fn take_failure(&mut self) -> bool {
        if !self.ui_ready || self.retry.is_none() || self.reported {
            return false;
        }
        self.reported = true;
        true
    }

    fn reconcile<E>(
        &mut self,
        named: bool,
        want: bool,
        now: std::time::Instant,
        apply: impl FnOnce(bool) -> Result<(), E>,
    ) -> Result<(), E> {
        if named {
            return Ok(());
        }
        if self.retry.is_some_and(|(failed, _)| failed != want) {
            self.retry = None;
            self.reported = false;
        }
        if self.applied == Some(want) {
            return Ok(());
        }
        if self.retry.is_some_and(|(_, until)| now < until) {
            return Ok(());
        }
        match apply(want) {
            Ok(()) => {
                self.applied = Some(want);
                self.retry = None;
                self.reported = false;
                Ok(())
            }
            Err(e) => {
                // The OS may have applied part of the change. Recheck even
                // when the user reverts to the last successful preference.
                self.applied = None;
                self.retry = Some((want, now + std::time::Duration::from_secs(30)));
                Err(e)
            }
        }
    }
}

// A state can arrive before the main WebView has subscribed to notices.
impl AppSyncState {
    pub(crate) fn login_ui_ready(&self, rt: &Rt) {
        let mut login = self.autostart.lock().unwrap_or_else(|e| e.into_inner());
        login.ui_ready = true;
        if login.take_failure() {
            let message = login_message(login.failure);
            drop(login);
            rt.notice("autostart_failed", message);
        }
    }
}

fn login_message(kind: Option<std::io::ErrorKind>) -> &'static str {
    use std::io::ErrorKind;
    match kind {
        Some(ErrorKind::AlreadyExists) => "A custom startup entry uses the same name. Review it in your system’s startup settings, then try again.",
        Some(ErrorKind::InvalidInput) => "This app location cannot be used at sign-in. Move Tetituts to a shorter path without special characters and reopen it.",
        _ => "Could not update launch at sign-in. Check your system’s startup permissions, then try again.",
    }
}

pub(crate) fn retry_autostart<R: Runtime>(
    app: &AppHandle<R>,
    state: &AppState,
) -> Result<(), tetituts::engine::api::EngineError> {
    let sync = app
        .try_state::<AppSyncState>()
        .ok_or_else(crate::ipc::state_unavailable)?;
    if state.backends.is_none_or(|v| v.named_profile)
        || app.try_state::<crate::login::LoginItem>().is_none()
    {
        return Err(crate::ipc::unavailable(
            "Manage launch at sign-in from the default profile.",
        ));
    }
    apply_autostart(app, &sync, state, true)
        .map_err(|err| crate::ipc::unavailable(login_message(Some(err.kind()))))
}

fn apply_autostart<R: Runtime>(
    app: &AppHandle<R>,
    sync: &AppSyncState,
    state: &AppState,
    retry: bool,
) -> std::io::Result<()> {
    let Some(mgr) = app.try_state::<crate::login::LoginItem>() else {
        return Ok(());
    };
    let mut login = sync.autostart.lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    let want = state.settings.autostart;
    if retry {
        // A newer settings snapshot or an automatic retry may have won.
        match login.retry {
            Some((pending, _)) if pending == want => login.retry = Some((want, now)),
            Some(_) => return Err(std::io::Error::other("Startup preference changed")),
            None => return Ok(()),
        }
    }
    let reported = login.reported;
    let result = login.reconcile(
        state.backends.is_none_or(|v| v.named_profile),
        want,
        now,
        |want| mgr.apply(app, want),
    );
    if let Err(e) = &result {
        login.failure = Some(e.kind());
        eprintln!("Tetituts: could not change startup settings: {e}");
    }
    let failure = login.take_failure().then(|| login_message(login.failure));
    let recovered = reported && login.retry.is_none();
    drop(login);
    if let Some(rt) = app.try_state::<Rt>() {
        if let Some(message) = failure {
            rt.notice("autostart_failed", message);
        } else if recovered {
            rt.notice("autostart_restored", "Launch at sign-in updated.");
        }
    }
    result
}

/// The native theme also reaches the page: `prefers-color-scheme` follows it
/// in all three WebViews, together with the title bar and the menus.
fn apply_theme<R: Runtime>(app: &AppHandle<R>, sync: &AppSyncState, want: Theme) {
    if let Some(theme) = sync.theme_change(want) {
        app.set_theme(theme);
    }
}

impl AppSyncState {
    /// The native theme to set when the saved choice differs from the applied
    /// one. The inner `None` follows the system.
    fn theme_change(&self, want: Theme) -> Option<Option<tauri::Theme>> {
        let mut applied = self.theme.lock().unwrap_or_else(|e| e.into_inner());
        (std::mem::replace(&mut *applied, want) != want).then(|| native_theme(want))
    }
}

pub(crate) fn native_theme(theme: Theme) -> Option<tauri::Theme> {
    match theme {
        Theme::System => None,
        Theme::Light => Some(tauri::Theme::Light),
        Theme::Dark => Some(tauri::Theme::Dark),
    }
}

#[derive(Default)]
struct ShortcutRegistration {
    owner: Option<DeviceId>,
    desired: Option<String>,
    active: Option<String>,
    pending: bool,
    attempts: u8,
    active_generation: u64,
    generation: u64,
}

impl ShortcutRegistration {
    fn request(&mut self, want: Option<String>, owner: Option<DeviceId>) -> Option<u64> {
        // Snapshots can coalesce two incoming sessions without a local
        // snapshot in between. A new owner gets its own registration retries.
        if self.desired != want || self.owner != owner {
            self.owner = owner;
            self.desired = want;
            self.generation += 1;
            self.pending = false;
            self.attempts = 0;
        }
        if self.pending || self.desired == self.active || self.attempts >= 2 {
            return None;
        }
        self.pending = true;
        self.attempts += 1;
        Some(self.generation)
    }

    fn install(
        &mut self,
        generation: u64,
        unregister: impl FnOnce(&str) -> bool,
        register: impl FnOnce(&str) -> bool,
    ) -> bool {
        if self.generation != generation {
            return true;
        }
        if let Some(old) = &self.active {
            if !unregister(old) {
                return false;
            }
            self.active = None;
        }
        if let Some(new) = &self.desired {
            if !register(new) {
                return false;
            }
            self.active = Some(new.clone());
            self.active_generation = generation;
        }
        self.pending = false;
        true
    }
}

fn shortcut_failed<R: Runtime>(app: &AppHandle<R>, generation: u64) {
    let sync = app.state::<AppSyncState>();
    let mut reg = sync.shortcut.lock().unwrap_or_else(|e| e.into_inner());
    if reg.generation != generation {
        return;
    }
    reg.pending = false;
    if reg.attempts == 1 && reg.desired.is_some() {
        drop(reg);
        if let Some(rt) = app.try_state::<Rt>() {
            rt.notice("shortcut_failed", "The return shortcut is unavailable. Open Tetituts and choose Take back control at the top of the window.");
        }
    }
}

fn apply_shortcut<R: Runtime>(app: &AppHandle<R>, sync: &AppSyncState, state: &AppState) {
    let Some(generation) = sync
        .shortcut
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .request(
            desired_shortcut(state),
            state
                .controlled_by
                .map(|by| by.peer)
                .or_else(|| state.shared_controllers.first().map(|p| p.device)),
        )
    else {
        return;
    };
    let handle = app.clone();
    if app
        .run_on_main_thread(move || {
            let sync = handle.state::<AppSyncState>();
            let mut reg = sync.shortcut.lock().unwrap_or_else(|e| e.into_inner());
            if reg.generation != generation {
                return;
            }
            let Some(gs) = handle.try_state::<GlobalShortcut<R>>() else {
                drop(reg);
                shortcut_failed(&handle, generation);
                return;
            };
            let installed = reg.install(
                generation,
                |old| gs.unregister(old).is_ok(),
                |new| {
                    let chord = new.to_owned();
                    gs.on_shortcut(new, move |app, _, event| {
                        if event.state() != ShortcutState::Pressed {
                            return;
                        }
                        let sync = app.state::<AppSyncState>();
                        let reg = sync.shortcut.lock().unwrap_or_else(|e| e.into_inner());
                        if reg.active_generation == generation
                            && reg.desired.as_ref() == Some(&chord)
                            && reg.active.as_ref() == Some(&chord)
                        {
                            drop(reg);
                            if let Some(rt) = app.try_state::<Rt>() {
                                rt.diagnostics
                                    .sender
                                    .record(tetituts::engine::diagnostics::Event::Shortcut);
                            }
                            take_over(app);
                        }
                    })
                    .is_ok()
                },
            );
            if !installed {
                drop(reg);
                shortcut_failed(&handle, generation);
            } else if reg.attempts > 1 && reg.desired.is_some() {
                drop(reg);
                if let Some(rt) = handle.try_state::<Rt>() {
                    rt.notice(
                        "shortcut_restored",
                        "The return shortcut is available again.",
                    );
                }
            }
        })
        .is_err()
    {
        shortcut_failed(app, generation);
    }
}

// ---------------------------------------------------------------- aksi

/// Panggil engine di thread sendiri (thread menu/pintasan tidak boleh menunggu engine).
fn engine<R: Runtime>(app: &AppHandle<R>, what: &'static str, cmd: EngineCommand) {
    let app = app.clone();
    std::thread::spawn(move || match app.try_state::<Rt>() {
        Some(rt) => {
            if let Err(e) = rt.call(cmd) {
                eprintln!("Tetituts: {what} failed: {e}");
            }
        }
        None => eprintln!("Tetituts: {what} failed because the runtime is not ready"),
    });
}

fn take_over<R: Runtime>(app: &AppHandle<R>) {
    engine(app, "take control", EngineCommand::TakeOver);
}

/// Alasan memunculkan jendela utama.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Raise {
    /// Pengguna sendiri (menu tray, ikon Dock): aplikasi sudah aktif.
    User,
    /// Prompt pairing dari jaringan: pengguna mungkin sedang di aplikasi lain.
    Prompt,
}

/// Operasi jendela untuk [`raise`]; tes memakai perekam (MockRuntime tidak melacak visibilitas).
pub(crate) trait Surface {
    fn show(&self);
    fn unminimize(&self);
    fn set_focus(&self);
    fn request_attention(&self);
}

impl<R: Runtime> Surface for tauri::WebviewWindow<R> {
    fn show(&self) {
        let _ = tauri::WebviewWindow::show(self);
    }
    fn unminimize(&self) {
        let _ = tauri::WebviewWindow::unminimize(self);
    }
    fn set_focus(&self) {
        let _ = tauri::WebviewWindow::set_focus(self);
    }
    fn request_attention(&self) {
        let _ = self.request_user_attention(Some(tauri::UserAttentionType::Critical));
    }
}

/// Tampilkan, pulihkan dari minimize (sebelum fokus: tao mengabaikan fokus jendela yang masih
/// diminimalkan), lalu fokuskan. Prompt pairing juga meminta perhatian: di macOS 14+
/// (aktivasi kooperatif) `set_focus` tidak lagi dijamin merebut fokus dari aplikasi aktif,
/// jadi ikon Dock memantul (Windows: tombol taskbar berkedip).
fn raise(w: &impl Surface, why: Raise) {
    w.show();
    w.unminimize();
    w.set_focus();
    if why == Raise::Prompt {
        w.request_attention();
    }
}

/// Munculkan dan fokuskan jendela utama (menu Tampilkan/Izinkan pemasangan, prompt
/// pairing, klik ikon Dock). `false` bila jendela utama tidak ada.
pub(crate) fn show_main<R: Runtime>(app: &AppHandle<R>, why: Raise) -> bool {
    let window = app.get_webview_window(MAIN_LABEL);
    #[cfg(target_os = "macos")]
    if window
        .as_ref()
        .is_some_and(|w| w.is_visible().is_ok_and(|visible| !visible))
        && app.tray_by_id(TRAY_ID).is_some()
    {
        let _ = app.set_dock_visibility(true);
    }
    show_found(window, why)
}

fn show_found(found: Option<impl Surface>, why: Raise) -> bool {
    let Some(w) = found else {
        return false;
    };
    raise(&w, why);
    true
}

/// Kait prompt pairing untuk jembatan: jendela dari `find` (nyata: jendela utama) dimunculkan
/// dengan `Raise::Prompt` (Dock memantul). Tes memberi `find` berupa perekam.
#[cfg(test)]
pub(crate) fn prompt_hook<S: Surface>(
    find: impl Fn() -> Option<S> + Send + 'static,
) -> crate::runtime::PromptHook {
    Box::new(move || {
        show_found(find(), Raise::Prompt);
    })
}

/// Kait prompt pairing untuk aplikasi nyata: pastikan eksekusi berjalan di thread utama UI.
pub(crate) fn main_prompt_hook<R: Runtime>(app: &AppHandle<R>) -> crate::runtime::PromptHook {
    let app = app.clone();
    Box::new(move || {
        let h = app.clone();
        let _ = app.run_on_main_thread(move || {
            show_main(&h, Raise::Prompt);
        });
    })
}

/// Items that bring up the main window. "Connect a computer" is one of them, so that the
/// countdown and the code dialog are visible.
fn menu_shows_main(id: &str) -> bool {
    matches!(id, ID_SHOW | ID_PAIR)
}

fn on_menu<R: Runtime>(app: &AppHandle<R>, id: &str) {
    if menu_shows_main(id) {
        show_main(app, Raise::User);
    }
    match id {
        ID_SHOW => {}
        ID_RECOVER => {
            if let Some(action) = app
                .try_state::<Rt>()
                .and_then(|rt| rt.read_state(recovery).flatten())
            {
                engine(app, action.label(), action.command());
            }
        }
        ID_PAIR => {
            if app
                .try_state::<Rt>()
                .and_then(|rt| rt.read_state(can_open_pairing))
                == Some(true)
            {
                engine(app, "open pairing", EngineCommand::OpenPairing);
            }
        }
        ID_DIAGNOSTICS => {
            let app = app.clone();
            let _ = std::thread::Builder::new()
                .name("copy-diagnostics".into())
                .spawn(move || {
                    use tauri_plugin_notification::NotificationExt;
                    let copied = app
                        .try_state::<Rt>()
                        .is_some_and(|rt| crate::diagnostics::report::copy(&rt).is_ok());
                    let message = if copied {
                        "Diagnostics copied to the clipboard."
                    } else {
                        "Could not copy diagnostics. Try again in Settings."
                    };
                    let _ = app
                        .notification()
                        .builder()
                        .title("Tetituts")
                        .body(message)
                        .show();
                });
        }
        ID_PAUSE => toggle_pause(app),
        ID_QUIT => app.exit(0),
        _ => {}
    }
}

fn toggle_pause<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    std::thread::spawn(move || {
        let Some(rt) = app.try_state::<Rt>() else {
            return;
        };
        if let Err(e) = toggle_pause_guarded(&rt) {
            eprintln!("Tetituts: could not pause clipboard sharing: {e}");
            // Paksa tampilan menyelaraskan centang dengan state hanya saat engine menolak.
            if let Some(ctl) = app.try_state::<TrayCtl<R>>() {
                *ctl.last.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            if let Some(s) = rt.state() {
                on_state(&app, &s);
            }
        }
    });
}

/// Jeda berbagi lewat penjaga yang sama dengan perintah IPC (`cmd_sharing`): tanpa kait
/// WS-31, Notice `belum_tersedia` dan engine tidak dipanggil. Centang menu berganti sendiri
/// saat diklik; acuan tetap state engine.
fn toggle_pause_guarded(rt: &Rt) -> Result<(), tetituts::engine::api::EngineError> {
    crate::cmd_sharing::require_sharing(rt)?;
    let pause = !rt.read_state(|s| s.clipboard.paused).unwrap_or(false);
    rt.call(EngineCommand::ClipboardPause(pause)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;
    use tauri_plugin_global_shortcut::Shortcut;
    use tetituts::engine::api::ControlledBy;

    #[test]
    fn show_and_pairing_menus_bring_the_main_window_up() {
        assert!(menu_shows_main(ID_SHOW));
        assert!(
            menu_shows_main(ID_PAIR),
            "the pairing countdown must be visible"
        );
        for id in [ID_RECOVER, ID_PAUSE, ID_QUIT] {
            assert!(!menu_shows_main(id), "{id}");
        }
    }

    fn fixture() -> AppState {
        let mut s: AppState = crate::testkit::fixture_state();
        s.controlled_by = None;
        s.focus = tetituts::engine::api::FocusState::local();
        s.pairing.open_until = None;
        s.me.listening = true;
        s
    }
    fn peer_id(s: &AppState, name: &str) -> tetituts::proto::DeviceId {
        s.peers.iter().find(|p| p.name == name).unwrap().id
    }

    #[test]
    fn status_covers_every_mode() {
        let mut s = fixture();
        assert_eq!(status_text(&s), "Connected to 1 computer"); // Office PC online
        for p in &mut s.peers {
            p.online = false;
        }
        assert_eq!(status_text(&s), "Not connected");
        let mac = peer_id(&s, "Mac Mini");
        s.controlled_by = Some(ControlledBy {
            peer: mac,
            broadcast: false,
        });
        assert_eq!(status_text(&s), "Controlled by Mac Mini");
        s.controlled_by = Some(ControlledBy {
            peer: [0u8; 32],
            broadcast: false,
        });
        assert_eq!(status_text(&s), "Controlled by another computer");
        s.controlled_by = None;
        s.focus.mode = FocusMode::Remote;
        s.focus.peer = Some(peer_id(&s, "Office PC"));
        assert_eq!(status_text(&s), "Control destination unavailable");
        for p in &mut s.peers {
            p.online = true;
        }
        assert_eq!(status_text(&s), "Controlling Office PC");
        s.focus.mode = FocusMode::Broadcast;
        s.focus.members = Some(Vec::new());
        assert_eq!(status_text(&s), "Starting Broadcast");
    }

    /// Pointer bersama: pemegang dan pengikut menyebut layar yang sama; pengikut
    /// tidak tampil sebagai "Controlling", dan butir kembali berarti "bawa ke sini".
    #[test]
    fn shared_pointer_status_and_return_label() {
        let mut s = fixture();
        assert_eq!(recovery(&s), None);
        // Pemegang: fokus lokal, tidak ada yang perlu dikembalikan.
        s.pointer_on = Some(s.me.id);
        assert_eq!(status_text(&s), "Pointer is on this computer");
        let v = view(&s);
        assert_eq!(v.recovery, None);
        assert_eq!(v.glyph, TrayGlyph::Connected);
        // Pengikut: fokus = pemegang.
        let pc = peer_id(&s, "Office PC");
        s.pointer_on = Some(pc);
        s.focus.mode = FocusMode::Remote;
        s.focus.peer = Some(pc);
        assert_eq!(status_text(&s), "Pointer is on Office PC");
        let v = view(&s);
        assert_eq!(v.recovery, Some(Recovery::BringPointer));
        assert_eq!(v.recovery.unwrap().label(), "Bring pointer here");
        // Lease klasik yang masuk tetap disebut apa adanya.
        s.controlled_by = Some(ControlledBy {
            peer: peer_id(&s, "Mac Mini"),
            broadcast: false,
        });
        assert_eq!(status_text(&s), "Controlled by Mac Mini");
    }

    #[test]
    fn only_one_recovery_matches_the_session_and_its_command() {
        let mut state = fixture();
        let pc = peer_id(&state, "Office PC");
        let local_status = status_text(&state);
        state.settings.shared_pointer = true;
        if cfg!(target_os = "linux") {
            assert_eq!(status_text(&state), local_status);
        } else {
            assert_eq!(status_text(&state), "Pointer location unknown");
        }
        assert_eq!(recovery(&state), None);
        state.focus = tetituts::engine::api::FocusState::remote(pc);
        let action = recovery(&state).unwrap();
        assert_eq!(action.label(), "Return to this computer");
        assert!(matches!(
            action.command(),
            EngineCommand::Focus(FocusTarget::Local)
        ));
        state.pointer_on = Some(pc);
        let action = recovery(&state).unwrap();
        assert_eq!(action.label(), "Bring pointer here");
        assert!(matches!(
            action.command(),
            EngineCommand::Focus(FocusTarget::Local)
        ));
        state.controlled_by = Some(ControlledBy {
            peer: pc,
            broadcast: true,
        });
        let v = view(&state);
        assert_eq!(v.status, "Receiving a broadcast from Office PC");
        let action = v.recovery.unwrap();
        assert_eq!(action.label(), "Take back control");
        assert!(matches!(action.command(), EngineCommand::TakeOver));
    }

    #[test]
    fn broadcast_menu_counts_active_devices_and_can_stop_during_startup() {
        let mut state: AppState = crate::testkit::fixture_state();
        state.controlled_by = None;
        state.focus.broadcast_mode = Some(BroadcastModeView::Keyboard);
        for p in &mut state.peers {
            p.online = true;
        }
        assert_eq!(
            status_text(&state),
            "Broadcasting to 2 computers · Keyboard"
        );
        let mac = peer_id(&state, "Mac Mini");
        state.focus.evicted.push(mac);
        let partial = view(&state);
        assert_eq!(partial.status, "Broadcasting to 1 computer · Keyboard");
        assert_eq!(partial.recovery, Some(Recovery::StopBroadcast));
        state.focus.members = Some(Vec::new());
        let starting = view(&state);
        assert_eq!(starting.status, "Starting Broadcast · Keyboard");
        let action = starting.recovery.unwrap();
        assert_eq!(action.label(), "Stop Broadcast");
        assert!(matches!(action.command(), EngineCommand::BroadcastStop));
    }

    #[test]
    fn tray_matches_duplicate_device_names_and_extends_ambiguous_id_prefixes() {
        let mut state = fixture();
        let pc = peer_id(&state, "Office PC");
        state.focus = tetituts::engine::api::FocusState::remote(pc);
        state.me.name = " OFFICE   pc ".into();
        assert_eq!(status_text(&state), "Controlling Office PC · ID 33333333");
        state.me.id[..4].copy_from_slice(&pc[..4]);
        assert_eq!(
            status_text(&state),
            "Controlling Office PC · ID 333333333333"
        );
    }

    #[test]
    fn only_default_profile_manages_login_and_failures_can_retry() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let mut sync = LoginSync::default();
        let never = |_| -> Result<(), ()> { panic!("unexpected OS change") };
        sync.reconcile(true, true, now, never).unwrap();
        sync.reconcile(false, true, now, |v| {
            assert!(v);
            Ok::<_, ()>(())
        })
        .unwrap();
        sync.reconcile(true, false, now, never).unwrap();
        assert!(sync.reconcile(false, false, now, |_| Err(())).is_err());
        assert!(!sync.take_failure());
        sync.ui_ready = true;
        assert!(sync.take_failure());
        assert!(!sync.take_failure());
        sync.reconcile(false, false, now, never).unwrap();
        sync.reconcile(false, false, now + Duration::from_secs(31), |v| {
            assert!(!v);
            Ok::<_, ()>(())
        })
        .unwrap();
        sync.reconcile(false, false, now + Duration::from_secs(32), never)
            .unwrap();
    }

    #[test]
    fn view_flags_follow_state() {
        let mut s = fixture();
        let v = view(&s);
        assert_eq!(v.recovery, None);
        assert!(v.pairing_enabled && !v.pause_checked);
        assert_eq!(v.pairing_label, "Connect a computer");

        s.controlled_by = Some(ControlledBy {
            peer: peer_id(&s, "Mac Mini"),
            broadcast: false,
        });
        let v = view(&s);
        assert_eq!(v.recovery, Some(Recovery::TakeBack));

        s.controlled_by = None;
        s.focus.mode = FocusMode::Remote;
        let v = view(&s);
        assert_eq!(v.recovery, Some(Recovery::ReturnLocal));

        s.focus = tetituts::engine::api::FocusState::local();
        s.pairing.open_until = Some(1);
        s.clipboard.paused = true;
        let v = view(&s);
        assert!(!v.pairing_enabled && v.pause_checked);
        assert_eq!(v.pairing_label, "Accepting requests");

        s.pairing.awaiting_decision = true;
        assert_eq!(view(&s).pairing_label, "Pairing in progress");
        s.pairing.open_until = None;
        let v = view(&s);
        assert_eq!(v.pairing_label, "Pairing in progress");
        assert!(!v.pairing_enabled);
        s.pairing.awaiting_decision = false;
        assert!(view(&s).pairing_enabled);
        s.me.listening = false;
        assert!(!view(&s).pairing_enabled);
    }

    #[test]
    fn glyph_follows_state_by_priority() {
        let mut s = fixture();
        assert_eq!(glyph(&s), TrayGlyph::Connected); // Office PC online
        assert_eq!(view(&s).glyph, TrayGlyph::Connected);
        for p in &mut s.peers {
            p.online = false;
        }
        assert_eq!(glyph(&s), TrayGlyph::Idle);
        // Dikendalikan = ada tautan hidup walau daftar peer belum menandainya online.
        s.controlled_by = Some(ControlledBy {
            peer: peer_id(&s, "Mac Mini"),
            broadcast: false,
        });
        assert_eq!(glyph(&s), TrayGlyph::Controlling);
        s.controlled_by = None;
        s.focus.mode = FocusMode::Remote;
        assert_eq!(glyph(&s), TrayGlyph::Controlling);
        s.focus.mode = FocusMode::Broadcast;
        assert_eq!(glyph(&s), TrayGlyph::Controlling);
        s.clipboard.paused = true;
        assert_eq!(glyph(&s), TrayGlyph::Controlling);
        s.focus = tetituts::engine::api::FocusState::local();
        assert_eq!(glyph(&s), TrayGlyph::Paused);
    }

    #[test]
    fn every_glyph_has_a_square_icon() {
        for g in [
            TrayGlyph::Idle,
            TrayGlyph::Connected,
            TrayGlyph::Controlling,
            TrayGlyph::Paused,
        ] {
            let img = tray_image(g);
            assert!(img.width() >= 32 && img.width() == img.height(), "{g:?}");
            assert_eq!(img.rgba().len(), (img.width() * img.height() * 4) as usize);
            // Bukan gambar kosong (ikon Idle macOS sengaja diredupkan, jadi tidak menuntut alfa penuh).
            assert!(img.rgba().chunks(4).any(|p| p[3] > 100), "{g:?}");
        }
        // Keadaan dibedakan oleh bentuk, jadi gambarnya harus berbeda.
        assert_ne!(
            tray_image(TrayGlyph::Connected).rgba(),
            tray_image(TrayGlyph::Controlling).rgba()
        );
        assert_ne!(
            tray_image(TrayGlyph::Connected).rgba(),
            tray_image(TrayGlyph::Paused).rgba()
        );
    }

    #[test]
    fn identical_states_give_equal_views() {
        let s = fixture();
        assert_eq!(view(&s), view(&s.clone()));
    }

    #[test]
    fn accelerator_from_chord() {
        let d = Chord::default();
        assert_eq!(
            chord_accelerator(&d).as_deref(),
            Some("Control+Alt+Shift+Escape")
        );
        let meta = Chord {
            ctrl: false,
            alt: false,
            shift: false,
            meta: true,
            key: "KeyT".into(),
        };
        assert_eq!(chord_accelerator(&meta).as_deref(), Some("Super+KeyT"));
        // tanpa modifier atau tuts tak dikenal: tidak sah
        assert_eq!(
            chord_accelerator(&Chord {
                ctrl: false,
                alt: false,
                shift: false,
                meta: false,
                key: "Escape".into()
            }),
            None
        );
        assert_eq!(
            chord_accelerator(&Chord {
                key: "Bogus".into(),
                ..Chord::default()
            }),
            None
        );
        // parser plugin menerima hasilnya
        for acc in [
            "Control+Alt+Shift+Escape",
            "Super+KeyT",
            "Control+Digit1",
            "Alt+F12",
            "Control+Space",
        ] {
            Shortcut::from_str(acc).unwrap_or_else(|e| panic!("{acc}: {e}"));
        }
        let digit = Chord {
            key: "Digit1".into(),
            ..Chord::default()
        };
        Shortcut::from_str(&chord_accelerator(&digit).unwrap()).unwrap();
    }

    #[test]
    fn shortcut_registration_retries_until_confirmed_or_exhausted() {
        let mut reg = ShortcutRegistration::default();
        let chord = Some("Control+Escape".to_owned());
        let owner = Some([1; 32]);
        let first = reg.request(chord.clone(), owner).unwrap();
        assert_eq!(reg.active, None);
        assert_eq!(reg.request(chord.clone(), owner), None);
        assert!(!reg.install(first, |_| panic!("nothing to unregister"), |_| false));
        reg.pending = false;
        assert_eq!(reg.active, None);
        assert_eq!(reg.request(chord.clone(), owner), Some(first));
        assert!(reg.install(first, |_| panic!("nothing to unregister"), |_| true));
        assert_eq!(reg.active, chord);
        assert_eq!(reg.request(chord.clone(), owner), None);
        let other = Some("Shift+Escape".to_owned());
        let next = reg.request(other.clone(), owner).unwrap();
        assert_ne!(first, next);
        assert!(reg.install(
            first,
            |_| panic!("late callback"),
            |_| panic!("late callback")
        ));
        assert_eq!(reg.active, chord);
        assert!(reg.install(
            next,
            |old| Some(old) == chord.as_deref(),
            |new| Some(new) == other.as_deref()
        ));
        assert_eq!(reg.active, other);
        let stop = reg.request(None, None).unwrap();
        assert!(reg.install(stop, |_| true, |_| panic!("nothing to register")));
        assert_eq!(reg.active, None);
    }

    #[test]
    fn shortcut_failures_do_not_exhaust_a_new_controllers_retries() {
        let mut reg = ShortcutRegistration::default();
        let chord = Some("Control+Escape".to_owned());
        let owner = Some([1; 32]);
        let first = reg.request(chord.clone(), owner).unwrap();
        for _ in 0..2 {
            assert!(!reg.install(first, |_| unreachable!(), |_| false));
            reg.pending = false;
            reg.request(chord.clone(), owner);
        }
        assert_eq!(reg.request(chord.clone(), owner), None);
        let next = reg.request(chord.clone(), Some([2; 32])).unwrap();
        assert_ne!(first, next);
        assert!(reg.install(first, |_| unreachable!(), |_| unreachable!()));
        assert!(reg.install(next, |_| unreachable!(), |_| true));
        assert_eq!(reg.active, chord);
    }

    #[test]
    fn shortcut_is_wanted_only_while_controlled() {
        let mut s = fixture();
        assert_eq!(desired_shortcut(&s), None);
        s.controlled_by = Some(ControlledBy {
            peer: peer_id(&s, "Mac Mini"),
            broadcast: false,
        });
        assert_eq!(
            desired_shortcut(&s).as_deref(),
            Some("Control+Alt+Shift+Escape")
        );
        s.settings.chord.key = "Nope".into();
        assert_eq!(desired_shortcut(&s), None);
    }

    #[test]
    fn wayland_receivers_do_not_advertise_an_x11_global_shortcut() {
        use tetituts::engine::api::{BackendView, DesktopBackend, DesktopSession};

        let mut s = fixture();
        s.controlled_by = Some(ControlledBy {
            peer: peer_id(&s, "Mac Mini"),
            broadcast: true,
        });
        s.backends = Some(BackendView {
            named_profile: false,
            desktop: DesktopBackend {
                session: DesktopSession::Wayland,
                wayland: true,
                ble: false,
            },
            radio: None,
            caps: Default::default(),
        });
        assert_eq!(desired_shortcut(&s), None);
        s.backends.as_mut().unwrap().desktop.session = DesktopSession::X11;
        assert!(desired_shortcut(&s).is_some());
    }

    #[test]
    fn recovery_uses_the_last_native_snapshot_when_the_workspace_is_unavailable() {
        use crate::testkit::Harness;

        let h = Harness::new();
        assert!(recover_control(h.rt()).is_err());
        let mut s = h.set_state();
        s.controlled_by = None;
        s.shared_controllers.clear();
        s.pointer_on = None;
        s.focus.mode = FocusMode::Local;
        h.rt().publish_state(s.clone());
        assert!(!recover_control(h.rt()).unwrap());
        assert!(h.sent().is_empty());
        for mode in [FocusMode::Remote, FocusMode::Broadcast] {
            s.focus.mode = mode;
            h.rt().publish_state(s.clone());
            assert!(recover_control(h.rt()).unwrap());
        }
        s.controlled_by = Some(ControlledBy {
            peer: [9; 32],
            broadcast: false,
        });
        h.rt().publish_state(s);
        assert!(recover_control(h.rt()).unwrap());
        assert_eq!(
            h.sent(),
            vec![
                EngineCommand::Focus(FocusTarget::Local),
                EngineCommand::BroadcastStop,
                EngineCommand::TakeOver,
            ]
        );
    }

    #[test]
    fn the_window_theme_follows_the_saved_setting() {
        // Tauri's mock runtime has no `set_theme`, so this covers the decision.
        let sync = AppSyncState::default();
        assert_eq!(sync.theme_change(Theme::System), None);
        for (saved, native) in [
            (Theme::Dark, Some(tauri::Theme::Dark)),
            (Theme::Light, Some(tauri::Theme::Light)),
            (Theme::System, None),
        ] {
            assert_eq!(sync.theme_change(saved), Some(native));
            assert_eq!(sync.theme_change(saved), None, "set only once");
        }
    }

    #[test]
    fn control_changes_do_not_open_a_window() {
        let app = tauri::test::mock_app();
        let h = app.handle();
        h.manage(AppSyncState::default());
        let mut s = fixture();
        s.controlled_by = Some(ControlledBy {
            peer: peer_id(&s, "Mac Mini"),
            broadcast: false,
        });
        on_state(h, &s);
        s.controlled_by = None;
        s.focus.mode = FocusMode::Remote;
        on_state(h, &s);
        assert!(h.webview_windows().is_empty());
    }

    #[derive(Clone, Default)]
    struct Recorder(std::sync::Arc<Mutex<Vec<&'static str>>>);
    impl Recorder {
        fn ops(&self) -> Vec<&'static str> {
            self.0.lock().unwrap().clone()
        }
        fn push(&self, op: &'static str) {
            self.0.lock().unwrap().push(op);
        }
    }
    impl Surface for Recorder {
        fn show(&self) {
            self.push("show");
        }
        fn unminimize(&self) {
            self.push("unminimize");
        }
        fn set_focus(&self) {
            self.push("focus");
        }
        fn request_attention(&self) {
            self.push("attention");
        }
    }

    #[test]
    fn raise_restores_before_focusing_and_prompts_ask_for_attention() {
        let user = Recorder::default();
        raise(&user, Raise::User);
        assert_eq!(user.ops(), ["show", "unminimize", "focus"]);
        let prompt = Recorder::default();
        raise(&prompt, Raise::Prompt);
        assert_eq!(prompt.ops(), ["show", "unminimize", "focus", "attention"]);
    }

    /// kait prompt yang dipasang `runtime::start` memunculkan
    /// jendela lewat jalur nyata (`show_found` -> `raise`) dan meminta perhatian.
    #[test]
    fn prompt_hook_raises_the_found_window_and_asks_for_attention() {
        let w = Recorder::default();
        let found = w.clone();
        let mut hook = prompt_hook(move || Some(found.clone()));
        hook();
        assert_eq!(w.ops(), ["show", "unminimize", "focus", "attention"]);
        let mut none = prompt_hook(|| None::<Recorder>);
        none();
    }

    #[test]
    fn show_main_targets_the_main_window_only() {
        let app = tauri::test::mock_app();
        let h = app.handle();
        assert!(!show_main(h, Raise::User), "tanpa jendela utama");
        tauri::WebviewWindowBuilder::new(h, "auxiliary", Default::default())
            .build()
            .unwrap();
        assert!(!show_main(h, Raise::Prompt));
        tauri::WebviewWindowBuilder::new(h, MAIN_LABEL, Default::default())
            .build()
            .unwrap();
        assert!(show_main(h, Raise::Prompt));
    }

    #[test]
    fn tray_pause_goes_through_the_sharing_guard() {
        use crate::testkit::Harness;
        let off = Harness::without_sharing();
        let err = toggle_pause_guarded(&off.rt()).unwrap_err();
        assert_eq!(err.code, tetituts::engine::api::codes::NOT_AVAILABLE);
        assert!(off.sent().is_empty(), "engine tidak boleh dipanggil");
        let events = off.events.lock().unwrap().clone();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, crate::app_rt::EV_NOTICE);
        assert_eq!(events[0].1["code"], "belum_tersedia");

        let on = Harness::new();
        toggle_pause_guarded(&on.rt()).unwrap();
        assert!(matches!(
            on.sent().as_slice(),
            [EngineCommand::ClipboardPause(true)]
        ));
    }
}
