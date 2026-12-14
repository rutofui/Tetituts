//! State Tauri yang dibangun `runtime.rs` untuk perintah desktop, identifikasi
//! monitor, dan tray. Akses melalui `tauri::State<'_, Rt>` atau `app.state::<Rt>()`.

use serde_json::Value;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tetituts::engine::api::{
    AppState, EngineCommand, EngineError, EngineEvent, EngineHandle, Reply,
};
use tetituts::ports::{OsPermissions, PermKind, PermStatus};

/// Nama event K-5.
pub const EV_STATE: &str = "tetituts://state";
pub const EV_PAIRING: &str = "tetituts://pairing";
pub const EV_LAYOUT_PREVIEW: &str = "tetituts://layout_preview";
pub const EV_TRANSFER: &str = "tetituts://transfer";
pub const EV_DIAGNOSIS: &str = "tetituts://diagnosis";
pub const EV_NOTICE: &str = "tetituts://notice";

/// Adaptor izin OS yang dibagi antara engine (`Adapters.permissions`) dan
/// perintah `os_permissions_*` (engine tidak punya perintah `RequestPermission`).
#[derive(Clone)]
pub struct SharedPerms(pub Arc<Mutex<Box<dyn OsPermissions>>>);

impl SharedPerms {
    pub fn new(inner: Box<dyn OsPermissions>) -> Self {
        SharedPerms(Arc::new(Mutex::new(inner)))
    }
}

impl OsPermissions for SharedPerms {
    fn status(&self) -> PermStatus {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).status()
    }
    fn request(&self, which: PermKind) -> io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .request(which)
    }
}

/// Pemancar event ke webview: `(nama_event, payload)`. Runtime nyata memakai
/// `AppHandle::emit`; tes memakai perekam.
pub type Emit = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// State Tauri runtime desktop. Dibangun `runtime::start`, didaftarkan dengan
/// `app.manage(rt)`.
pub struct Rt {
    pub engine: EngineHandle,
    /// `AppState` terakhir dari `EngineEvent::State` (diperbarui jembatan event).
    pub last_state: Arc<Mutex<Option<AppState>>>,
    pub perms: SharedPerms,
    pub emit: Emit,
    /// Direktori profil (config) tempat `peers.json`, `settings.json`, `layout.json`.
    pub profile_dir: PathBuf,
    /// Kait berbagi terpasang di engine; `runtime::build` selalu `true` (T1).
    /// `false` (hanya runtime uji) = keenam perintah berbagi membalas Notice + galat
    /// `belum_tersedia` tanpa memanggil engine (`cmd_sharing`).
    pub sharing: bool,
    /// Notice dari `runtime::start` (mis. folder penerimaan tak dapat dipakai). Dipancarkan
    /// saat webview pertama memanggil `app_state`: event sebelum halaman dimuat hilang.
    pub startup_notices: Mutex<Vec<(&'static str, String)>>,
}

impl Rt {
    pub fn call(&self, cmd: EngineCommand) -> Result<Reply, EngineError> {
        self.engine.call(cmd)
    }

    /// Kirim perintah yang hasilnya `()` (`Reply::Done`).
    pub(crate) fn done(&self, cmd: EngineCommand) -> Result<(), EngineError> {
        match self.call(cmd)? {
            Reply::Done => Ok(()),
            _ => Err(crate::ipc::unexpected()),
        }
    }

    /// Pancarkan `tetituts://notice` berbentuk `EngineEvent::Notice`.
    pub fn notice(&self, code: &'static str, message: impl Into<String>) {
        let event = EngineEvent::Notice {
            code,
            message: message.into(),
        };
        if let Ok(payload) = serde_json::to_value(&event) {
            (self.emit)(EV_NOTICE, payload);
        }
    }

    /// Pancarkan (sekali) Notice yang tertunda sejak start.
    pub fn flush_startup_notices(&self) {
        let pending = std::mem::take(
            &mut *self
                .startup_notices
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        );
        for (code, message) in pending {
            self.notice(code, message);
        }
    }

    /// Only copy the fields needed for small queries. Do not perform I/O or
    /// re-enter the runtime from the callback while the snapshot is locked.
    pub(crate) fn read_state<T>(&self, read: impl FnOnce(&AppState) -> T) -> Option<T> {
        let state = self.last_state.lock().unwrap_or_else(|e| e.into_inner());
        state.as_ref().map(read)
    }

    pub(crate) fn has_state(&self) -> bool {
        self.last_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub fn state(&self) -> Option<AppState> {
        self.read_state(Clone::clone)
    }

    /// Simpan snapshot dan pancarkan `tetituts://state`. Emit terjadi di bawah kunci
    /// agar urutan event sama dengan urutan snapshot tersimpan.
    pub fn publish_state(&self, mut state: AppState) {
        crate::cmd_drag::mark_results(&mut state);
        let payload = crate::ipc::state_json(&mut state).unwrap_or(Value::Null);
        let mut g = self.last_state.lock().unwrap_or_else(|e| e.into_inner());
        *g = Some(state);
        (self.emit)(EV_STATE, payload);
    }

    /// Ubah snapshot terakhir secara atomik (tanpa menimpa snapshot engine yang
    /// lebih baru); bila `f` mengembalikan `true`, snapshot dipancarkan.
    pub fn patch_state(&self, f: impl FnOnce(&mut AppState) -> bool) {
        let mut g = self.last_state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(state) = g.as_mut() {
            if f(state) {
                let payload = crate::ipc::state_json(state).unwrap_or(Value::Null);
                (self.emit)(EV_STATE, payload);
            }
        }
    }
}
