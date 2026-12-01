//! Tray, overlay indikator, pintasan global ambil alih, dan autostart (WS-40 butir 5 dan 6).
//! Antarmuka beku di dalam WS-40 (dipanggil dari `main.rs`/`runtime.rs`):
//! - `install(app)`: pasang ikon tray + menu; membaca `app.state::<crate::app_rt::Rt>()`.
//! - `on_state(app, state)`: dipanggil jembatan event untuk tiap `AppState` baru
//!   (perbarui status tray, tampil/sembunyikan overlay indikator).
//!
//! Keputusan:
//! - Overlay `indicator` dibuat dinamis (lazy, sekali) dari sini dan dipakai ulang (hide/show);
//!   labelnya cocok dengan `capabilities/indicator.json`.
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
use tauri::{AppHandle, Manager, PhysicalPosition, Runtime, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{GlobalShortcut, ShortcutState};
use tetituts::engine::api::{AppState, Chord, EngineCommand, FocusMode};
use tetituts::proto::FocusTarget;

pub const TRAY_ID: &str = "main";
/// Label jendela overlay; sama dengan `windows` di `capabilities/indicator.json`.
pub const INDICATOR_LABEL: &str = "indicator";
pub(crate) const MAIN_LABEL: &str = "main";

const ID_SHOW: &str = "show";
const ID_LOCAL: &str = "local";
const ID_TAKEOVER: &str = "takeover";
const ID_PAIR: &str = "pair";
const ID_PAUSE: &str = "pause";
const ID_QUIT: &str = "quit";

const INDICATOR_W: f64 = 368.0;
const INDICATOR_H: f64 = 54.0;
const INDICATOR_TOP: f64 = 40.0;

// ---------------------------------------------------------------- logika murni

/// Keadaan yang digambar ikon tray. Urutan prioritas ada di [`glyph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayGlyph {
    /// Tidak ada perangkat terhubung: tanda diredupkan.
    Idle,
    /// Setidaknya satu tautan hidup.
    Connected,
    /// Mouse dan keyboard sedang berada di perangkat lain: tambahan titik.
    Controlling,
    /// Berbagi dijeda: tambahan dua batang.
    Paused,
}

/// Jeda menang atas segalanya (pengguna memintanya secara eksplisit), lalu "input sedang di
/// perangkat lain", lalu "ada tautan hidup".
pub fn glyph(state: &AppState) -> TrayGlyph {
    if state.clipboard.paused {
        TrayGlyph::Paused
    } else if state.focus.mode != FocusMode::Local {
        TrayGlyph::Controlling
    } else if state.controlled_by.is_some() || state.peers.iter().any(|p| p.online) {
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

/// Tampilan tray/overlay yang diturunkan dari `AppState`; dibandingkan agar state beruntun
/// (hingga 10 Hz) yang tak mengubah apa pun tidak menyentuh menu atau jendela.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayView {
    pub status: String,
    pub glyph: TrayGlyph,
    pub can_return_local: bool,
    pub can_take_over: bool,
    pub pairing_open: bool,
    pub pairing_enabled: bool,
    pub pause_checked: bool,
    /// Overlay tampil: dikendalikan (Ambil alih) atau pengendali yang fokusnya di peer.
    pub overlay: bool,
}

fn peer_name(state: &AppState, id: &tetituts::proto::DeviceId) -> String {
    state
        .peers
        .iter()
        .find(|p| &p.id == id)
        .map_or_else(|| "perangkat lain".to_string(), |p| p.name.clone())
}

pub fn status_text(state: &AppState) -> String {
    if let Some(by) = &state.controlled_by {
        return format!("Dikendalikan oleh {}", peer_name(state, &by.peer));
    }
    match (state.focus.mode, &state.focus.peer) {
        (FocusMode::Remote, Some(p)) => return format!("Mengendalikan {}", peer_name(state, p)),
        (FocusMode::Broadcast, _) => {
            let n = state.focus.members.as_ref().map_or(0, Vec::len);
            return format!("Mengendalikan {n} perangkat");
        }
        _ => {}
    }
    match state.peers.iter().filter(|p| p.online).count() {
        0 => "Tidak terhubung".to_string(),
        n => format!("Terhubung ke {n} perangkat"),
    }
}

pub fn pair_label(open: bool) -> &'static str {
    if open {
        "Pemasangan terbuka\u{2026}"
    } else {
        "Izinkan pemasangan (60 detik)"
    }
}

pub fn view(state: &AppState) -> TrayView {
    let pairing_open = state.pairing.open_until.is_some();
    TrayView {
        status: status_text(state),
        glyph: glyph(state),
        can_return_local: state.focus.mode != FocusMode::Local,
        can_take_over: state.controlled_by.is_some(),
        pairing_open,
        pairing_enabled: !pairing_open && state.me.listening,
        pause_checked: state.clipboard.paused,
        overlay: state.controlled_by.is_some() || state.focus.mode != FocusMode::Local,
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
    state
        .controlled_by
        .as_ref()
        .and_then(|_| chord_accelerator(&state.settings.chord))
}

/// Pojok kiri atas overlay (fisik): tengah atas monitor, `margin` logis dari tepi atas.
pub fn top_center(mon_x: i32, mon_y: i32, mon_w: u32, scale: f64) -> (i32, i32) {
    let w = (INDICATOR_W * scale).round() as i64;
    let x = i64::from(mon_x) + (i64::from(mon_w) - w) / 2;
    let y = i64::from(mon_y) + (INDICATOR_TOP * scale).round() as i64;
    (x as i32, y as i32)
}

// ---------------------------------------------------------------- tray

/// Keadaan sinkronisasi shell yang terpisah dari ikon tray agar overlay, autostart,
/// dan pintasan global tetap berjalan meski tray OS tidak tersedia.
#[derive(Default)]
pub struct AppSyncState {
    overlay: Mutex<Option<bool>>,
    autostart: Mutex<Option<bool>>,
    shortcut: Mutex<Option<String>>,
}

struct TrayCtl<R: Runtime> {
    status: MenuItem<R>,
    local: MenuItem<R>,
    takeover: MenuItem<R>,
    pair: MenuItem<R>,
    pause: CheckMenuItem<R>,
    last: Mutex<Option<TrayView>>,
    last_glyph: Mutex<Option<TrayGlyph>>,
}

pub fn install<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "status", "Tidak terhubung", false, None::<&str>)?;
    let show = MenuItem::with_id(app, ID_SHOW, "Tampilkan Tetituts", true, None::<&str>)?;
    let local = MenuItem::with_id(
        app,
        ID_LOCAL,
        "Kembali ke komputer ini",
        false,
        None::<&str>,
    )?;
    let takeover = MenuItem::with_id(app, ID_TAKEOVER, "Ambil alih", false, None::<&str>)?;
    let pair = MenuItem::with_id(app, ID_PAIR, pair_label(false), true, None::<&str>)?;
    // Tanpa kait berbagi (WS-31) menu jeda nonaktif: sama dengan penjaga perintah berbagi.
    let sharing = app.try_state::<Rt>().is_some_and(|rt| rt.sharing);
    let pause =
        CheckMenuItem::with_id(app, ID_PAUSE, "Jeda berbagi", sharing, false, None::<&str>)?;
    let quit = MenuItem::with_id(app, ID_QUIT, "Keluar", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &status,
            &PredefinedMenuItem::separator(app)?,
            &show,
            &local,
            &takeover,
            &pair,
            &pause,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    // `icon_templated` = `icon` di Windows/Linux; di macOS gambar dipakai sebagai template.
    TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Tetituts")
        .icon_templated(tray_image(TrayGlyph::Idle))
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
        .build(app)?;
    if app.try_state::<AppSyncState>().is_none() {
        app.manage(AppSyncState::default());
    }
    app.manage(TrayCtl {
        status,
        local,
        takeover,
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

fn sync_overlay_and_prefs<R: Runtime>(
    app: &AppHandle<R>,
    sync: &AppSyncState,
    state: &AppState,
    v: &TrayView,
) {
    let show_changed = {
        let mut last = sync.overlay.lock().unwrap_or_else(|e| e.into_inner());
        if *last == Some(v.overlay) {
            false
        } else {
            *last = Some(v.overlay);
            true
        }
    };
    if show_changed {
        let handle = app.clone();
        let show = v.overlay;
        if let Err(e) = app.run_on_main_thread(move || {
            if let Err(e) = set_overlay(&handle, show) {
                eprintln!("Tetituts: overlay indikator gagal: {e}");
            }
        }) {
            eprintln!("Tetituts: overlay tidak dapat dijadwalkan: {e}");
        }
    }
    apply_autostart(app, sync, state.settings.autostart);
    apply_shortcut(app, sync, desired_shortcut(state));
}

pub fn on_state<R: Runtime>(app: &AppHandle<R>, state: &AppState) {
    let v = view(state);
    if let Some(sync) = app.try_state::<AppSyncState>() {
        sync_overlay_and_prefs(app, &sync, state, &v);
    }
    let Some(ctl) = app.try_state::<TrayCtl<R>>() else {
        return;
    };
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
            eprintln!("Tetituts: tray tidak dapat diperbarui: {e}");
        }
    }
}

/// Thread utama: teks/aktif/centang menu, tooltip, dan ikon (hanya bila glyph berubah).
fn apply_view<R: Runtime>(app: &AppHandle<R>, v: &TrayView) {
    if let Some(ctl) = app.try_state::<TrayCtl<R>>() {
        let log = |what: &str, r: tauri::Result<()>| {
            if let Err(e) = r {
                eprintln!("Tetituts: tray {what} gagal: {e}");
            }
        };
        log("status", ctl.status.set_text(&v.status));
        log("kembali", ctl.local.set_enabled(v.can_return_local));
        log("ambil alih", ctl.takeover.set_enabled(v.can_take_over));
        log("pemasangan", ctl.pair.set_text(pair_label(v.pairing_open)));
        log("pemasangan", ctl.pair.set_enabled(v.pairing_enabled));
        log("jeda", ctl.pause.set_checked(v.pause_checked));
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(format!("Tetituts: {}", v.status)));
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
                eprintln!("Tetituts: ikon tray gagal diperbarui: {e}");
            }
        }
    }
}

fn set_overlay<R: Runtime>(app: &AppHandle<R>, show: bool) -> tauri::Result<()> {
    let window = match app.get_webview_window(INDICATOR_LABEL) {
        Some(w) => w,
        None if !show => return Ok(()),
        None => WebviewWindowBuilder::new(
            app,
            INDICATOR_LABEL,
            WebviewUrl::App("indicator.html".into()),
        )
        .title("Indikator Tetituts")
        .inner_size(INDICATOR_W, INDICATOR_H)
        .decorations(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .closable(false)
        .shadow(false)
        .focused(false)
        .focusable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .visible(false)
        .build()?,
    };
    if show {
        // MockRuntime tidak mengimplementasikan primary_monitor (panik): lewati di tes.
        if !cfg!(test) {
            if let Ok(Some(m)) = app.primary_monitor() {
                let (x, y) = top_center(
                    m.position().x,
                    m.position().y,
                    m.size().width,
                    m.scale_factor(),
                );
                window.set_position(PhysicalPosition::new(x, y))?;
            }
        }
        window.show()
    } else {
        window.hide()
    }
}

fn apply_autostart<R: Runtime>(app: &AppHandle<R>, sync: &AppSyncState, want: bool) {
    let mut last = sync.autostart.lock().unwrap_or_else(|e| e.into_inner());
    if *last == Some(want) {
        return;
    }
    // Tanpa plugin (tes runtime tiruan) tidak ada yang diterapkan dan tidak dicatat.
    let Some(mgr) = app.try_state::<tauri_plugin_autostart::AutoLaunchManager>() else {
        return;
    };
    // Dicatat walau gagal: satu percobaan per perubahan nilai, tanpa banjir log tiap state.
    *last = Some(want);
    if mgr.is_enabled().is_ok_and(|now| now == want) {
        return;
    }
    let r = if want { mgr.enable() } else { mgr.disable() };
    if let Err(e) = r {
        eprintln!("Tetituts: autostart gagal diubah: {e}");
    }
}

fn apply_shortcut<R: Runtime>(app: &AppHandle<R>, sync: &AppSyncState, want: Option<String>) {
    if app.try_state::<GlobalShortcut<R>>().is_none() {
        return;
    }
    let (old, new_opt) = {
        let mut cur = sync.shortcut.lock().unwrap_or_else(|e| e.into_inner());
        if *cur == want {
            return;
        }
        let old = cur.take();
        *cur = want.clone();
        (old, want)
    };
    let handle = app.clone();
    if let Err(e) = app.run_on_main_thread(move || {
        let Some(gs) = handle.try_state::<GlobalShortcut<R>>() else {
            return;
        };
        if let Some(old) = old {
            if let Err(e) = gs.unregister(old.as_str()) {
                eprintln!("Tetituts: pintasan {old} gagal dilepas: {e}");
            }
        }
        if let Some(new) = new_opt {
            let r = gs.on_shortcut(new.as_str(), |app, _, event| {
                if event.state() == ShortcutState::Pressed {
                    take_over(app);
                }
            });
            if let Err(e) = r {
                eprintln!("Tetituts: pintasan ambil alih {new} gagal didaftarkan: {e}");
            }
        }
    }) {
        eprintln!("Tetituts: pintasan tidak dapat dijadwalkan: {e}");
    }
}

// ---------------------------------------------------------------- aksi

/// Panggil engine di thread sendiri (thread menu/pintasan tidak boleh menunggu engine).
fn engine<R: Runtime>(app: &AppHandle<R>, what: &'static str, cmd: EngineCommand) {
    let app = app.clone();
    std::thread::spawn(move || match app.try_state::<Rt>() {
        Some(rt) => {
            if let Err(e) = rt.call(cmd) {
                eprintln!("Tetituts: {what} gagal: {e}");
            }
        }
        None => eprintln!("Tetituts: {what} gagal: runtime belum siap"),
    });
}

fn take_over<R: Runtime>(app: &AppHandle<R>) {
    engine(app, "ambil alih", EngineCommand::TakeOver);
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
    show_found(app.get_webview_window(MAIN_LABEL), why)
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

/// Menu yang memunculkan jendela utama: "Izinkan pemasangan" juga, agar hitung mundur dan
/// dialog kode di panel Perangkat terlihat.
fn menu_shows_main(id: &str) -> bool {
    matches!(id, ID_SHOW | ID_PAIR)
}

fn on_menu<R: Runtime>(app: &AppHandle<R>, id: &str) {
    if menu_shows_main(id) {
        show_main(app, Raise::User);
    }
    match id {
        ID_SHOW => {}
        ID_LOCAL => engine(
            app,
            "kembali ke komputer ini",
            EngineCommand::Focus(FocusTarget::Local),
        ),
        ID_TAKEOVER => take_over(app),
        ID_PAIR => engine(app, "buka pemasangan", EngineCommand::OpenPairing),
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
            eprintln!("Tetituts: jeda berbagi gagal: {e}");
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
    let pause = !rt.state().is_some_and(|s| s.clipboard.paused);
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
            "hitung mundur pemasangan harus terlihat"
        );
        for id in [ID_LOCAL, ID_TAKEOVER, ID_PAUSE, ID_QUIT] {
            assert!(!menu_shows_main(id), "{id}");
        }
    }

    fn fixture() -> AppState {
        let mut s: AppState =
            serde_json::from_str(include_str!("../../fixtures/ipc/app_state.json")).unwrap();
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
        assert_eq!(status_text(&s), "Terhubung ke 1 perangkat"); // PC Kantor online
        for p in &mut s.peers {
            p.online = false;
        }
        assert_eq!(status_text(&s), "Tidak terhubung");
        let mac = peer_id(&s, "Mac Mini");
        s.controlled_by = Some(ControlledBy {
            peer: mac,
            broadcast: false,
        });
        assert_eq!(status_text(&s), "Dikendalikan oleh Mac Mini");
        s.controlled_by = Some(ControlledBy {
            peer: [0u8; 32],
            broadcast: false,
        });
        assert_eq!(status_text(&s), "Dikendalikan oleh perangkat lain");
        s.controlled_by = None;
        s.focus.mode = FocusMode::Remote;
        s.focus.peer = Some(peer_id(&s, "PC Kantor"));
        assert_eq!(status_text(&s), "Mengendalikan PC Kantor");
        s.focus.mode = FocusMode::Broadcast;
        s.focus.members = Some(Vec::new());
        assert_eq!(status_text(&s), "Mengendalikan 0 perangkat");
    }

    #[test]
    fn view_flags_follow_state() {
        let mut s = fixture();
        let v = view(&s);
        assert!(!v.can_return_local && !v.can_take_over && !v.overlay);
        assert!(v.pairing_enabled && !v.pairing_open && !v.pause_checked);

        s.controlled_by = Some(ControlledBy {
            peer: peer_id(&s, "Mac Mini"),
            broadcast: false,
        });
        let v = view(&s);
        assert!(v.can_take_over && v.overlay && !v.can_return_local);

        s.controlled_by = None;
        s.focus.mode = FocusMode::Remote;
        let v = view(&s);
        assert!(v.can_return_local && v.overlay && !v.can_take_over);

        s.focus = tetituts::engine::api::FocusState::local();
        s.pairing.open_until = Some(1);
        s.clipboard.paused = true;
        let v = view(&s);
        assert!(v.pairing_open && !v.pairing_enabled && v.pause_checked && !v.overlay);
        assert_eq!(pair_label(true), "Pemasangan terbuka\u{2026}");
        assert_eq!(pair_label(false), "Izinkan pemasangan (60 detik)");

        s.pairing.open_until = None;
        s.me.listening = false;
        assert!(!view(&s).pairing_enabled);
    }

    #[test]
    fn glyph_follows_state_by_priority() {
        let mut s = fixture();
        assert_eq!(glyph(&s), TrayGlyph::Connected); // PC Kantor online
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
        assert_eq!(glyph(&s), TrayGlyph::Connected);
        s.controlled_by = None;
        s.focus.mode = FocusMode::Remote;
        assert_eq!(glyph(&s), TrayGlyph::Controlling);
        s.focus.mode = FocusMode::Broadcast;
        assert_eq!(glyph(&s), TrayGlyph::Controlling);
        s.clipboard.paused = true;
        assert_eq!(glyph(&s), TrayGlyph::Paused, "jeda menang atas kendali");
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
    fn indicator_is_centered_below_the_top_edge() {
        assert_eq!(top_center(0, 0, 1920, 1.0), (776, 40));
        assert_eq!(top_center(-3456, 0, 3456, 2.0), (-3456 + 1360, 80));
    }

    #[test]
    fn indicator_label_matches_its_capability() {
        let cap: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/indicator.json")).unwrap();
        assert_eq!(cap["windows"], serde_json::json!([INDICATOR_LABEL]));
        let main: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/main.json")).unwrap();
        assert_eq!(main["windows"], serde_json::json!([MAIN_LABEL]));
    }

    // Runtime tiruan: overlay dibuat lazy lalu dipakai ulang. `install` tidak diuji di sini:
    // menu muda macOS hanya dapat dibuat di thread utama (bukan thread tes).
    #[test]
    fn mock_runtime_overlay_is_lazy_and_reused() {
        let app = tauri::test::mock_app();
        let h = app.handle();
        let mut s = fixture();
        on_state(h, &s); // tanpa TrayCtl: tidak panik
        set_overlay(h, false).unwrap();
        assert!(
            h.get_webview_window(INDICATOR_LABEL).is_none(),
            "tidak dibuat bila tak perlu"
        );
        s.controlled_by = Some(ControlledBy {
            peer: peer_id(&s, "Mac Mini"),
            broadcast: false,
        });
        assert!(view(&s).overlay);
        set_overlay(h, true).unwrap();
        assert!(h.get_webview_window(INDICATOR_LABEL).is_some());
        set_overlay(h, true).unwrap(); // dipakai ulang: tidak galat label ganda
        set_overlay(h, false).unwrap();
        assert!(
            h.get_webview_window(INDICATOR_LABEL).is_some(),
            "disembunyikan, bukan dibuang"
        );
        assert_eq!(h.webview_windows().len(), 1);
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

    /// C-1 (review-WS-40-ulang-2): kait prompt yang dipasang `runtime::start` memunculkan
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
        tauri::WebviewWindowBuilder::new(h, INDICATOR_LABEL, Default::default())
            .build()
            .unwrap();
        assert!(!show_main(h, Raise::Prompt), "overlay bukan jendela utama");
        tauri::WebviewWindowBuilder::new(h, MAIN_LABEL, Default::default())
            .build()
            .unwrap();
        assert!(show_main(h, Raise::Prompt));
    }

    #[test]
    fn tray_pause_goes_through_the_sharing_guard() {
        use crate::cmd_state::testkit::Harness;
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
