//! State Tauri yang dibangun `runtime.rs` untuk perintah desktop, identifikasi
//! monitor, dan tray. Akses melalui `tauri::State<'_, Rt>` atau `app.state::<Rt>()`.

use serde_json::Value;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tetituts::engine::api::{
    AppState, EngineCommand, EngineError, EngineEvent, EngineHandle, Reply, Settings,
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
    pub diagnostics: crate::diagnostics::Log,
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
    pub selections: Mutex<Selections>,
    /// Notice dari `runtime::start` (mis. folder penerimaan tak dapat dipakai). Dipancarkan
    /// saat webview pertama memanggil `app_state`: event sebelum halaman dimuat hilang.
    pub startup_notices: Mutex<Vec<(&'static str, String)>>,
}

/// Only the main webview has file IPC permissions. Native grants live in
/// this runtime, so they cannot cross profiles or survive a restart.
#[derive(Default)]
pub struct Selections {
    files: std::collections::HashMap<PathBuf, std::time::Instant>,
    destination: Option<(PathBuf, std::time::Instant)>,
}

impl Selections {
    pub(crate) const MAX_PATHS: usize = 10_000;
    const TTL: std::time::Duration = std::time::Duration::from_secs(600);
    pub(crate) fn local(path: &std::path::Path) -> bool {
        #[cfg(windows)]
        if !matches!(path.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
        {
            return false;
        }
        path.is_absolute()
            && !path
                .components()
                .any(|part| part == std::path::Component::ParentDir)
    }
    /// Validate the whole native drop before touching the previous draft.
    /// The OS can supply roots, network paths or more than the picker limit.
    pub fn add_files(&mut self, paths: &[PathBuf]) -> bool {
        if paths.len() > Self::MAX_PATHS
            || paths.iter().any(|p| {
                !Self::local(p)
                    || p.file_name().is_none()
                    || p.to_str()
                        .is_none_or(|s| crate::ipc::check_abs_path("Selected path", s).is_err())
            })
        {
            return false;
        }
        let now = std::time::Instant::now();
        self.files.retain(|_, expiry| *expiry > now);
        if self.files.len().saturating_add(paths.len()) > Self::MAX_PATHS {
            self.files.clear();
        }
        for path in paths {
            self.files.insert(path.clone(), now + Self::TTL);
        }
        true
    }

    /// Consume a whole batch once. Save its original deadlines for a retry
    /// when the engine explicitly declines the offer.
    pub fn take_files(&mut self, paths: &[PathBuf]) -> Option<Vec<std::time::Instant>> {
        let now = std::time::Instant::now();
        let mut unique = std::collections::HashSet::with_capacity(paths.len());
        if paths.is_empty()
            || !paths
                .iter()
                .all(|p| unique.insert(p) && self.files.get(p).is_some_and(|expiry| *expiry > now))
        {
            return None;
        }
        Some(
            paths
                .iter()
                .map(|p| self.files.remove(p).expect("checked above"))
                .collect(),
        )
    }

    pub fn restore_files(&mut self, paths: Vec<PathBuf>, deadlines: Vec<std::time::Instant>) {
        let now = std::time::Instant::now();
        if paths.len() != deadlines.len()
            || self.files.len().saturating_add(paths.len()) > Self::MAX_PATHS
            || deadlines.iter().any(|deadline| *deadline <= now)
        {
            return;
        }
        for (path, deadline) in paths.into_iter().zip(deadlines) {
            self.files.entry(path).or_insert(deadline);
        }
    }
    pub fn choose_dir(&mut self, path: PathBuf) {
        self.destination =
            Self::local(&path).then(|| (path, std::time::Instant::now() + Self::TTL));
    }
    pub fn permits_dir(&self, path: &std::path::Path) -> bool {
        self.destination
            .as_ref()
            .is_some_and(|(p, expiry)| path == p && *expiry > std::time::Instant::now())
    }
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
        self.diagnostics.observe(&event);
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
        let mut g = self.last_state.lock().unwrap_or_else(|e| e.into_inner());
        // An engine event queued before a successful write may arrive after
        // its receipt. Keep live connection and lock changes from the event.
        if let Some(saved) = g.as_ref().filter(|s| s.settings_rev > state.settings_rev) {
            state.settings.clone_from(&saved.settings);
            state.settings_rev = saved.settings_rev;
            state.clipboard.paused = state.session_blocked || state.settings.clipboard_paused;
        }
        let payload = crate::ipc::state_json(&mut state).unwrap_or(Value::Null);
        *g = Some(state);
        (self.emit)(EV_STATE, payload);
    }

    /// Cache the committed settings for immediate reads, without synthesizing
    /// a state event or overwriting a newer edit from the tray.
    pub(crate) fn cache_settings(&self, saved: Settings, rev: Option<u64>) {
        self.patch_state(|st| {
            if rev.is_none_or(|r| st.settings_rev < r) {
                st.clipboard.paused = st.session_blocked || saved.clipboard_paused;
                st.settings = saved;
                if let Some(r) = rev {
                    st.settings_rev = r;
                }
            }
            false
        });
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

#[cfg(test)]
mod selection_tests {
    use super::*;

    #[test]
    fn a_rejected_drop_neither_replaces_the_draft_nor_extends_its_lifetime() {
        let mut selections = Selections::default();
        let first = std::env::temp_dir().join("reviewed");
        let other = first.with_file_name("unexpected");
        let paths = std::slice::from_ref(&first);
        assert!(selections.add_files(paths));
        let deadline = selections.files[&first];
        assert!(!selections.add_files(&[other.clone(), "relative".into()]));
        assert!(!selections.add_files(&vec![other.clone(); Selections::MAX_PATHS + 1]));
        assert!(selections.take_files(&[other]).is_none());
        assert!(selections
            .take_files(&[first.clone(), first.clone()])
            .is_none());
        let deadlines = selections.take_files(paths).unwrap();
        selections.restore_files(paths.to_vec(), deadlines);
        assert_eq!(selections.files[&first], deadline);
        let _ = selections.take_files(paths);
        selections.restore_files(paths.to_vec(), vec![std::time::Instant::now()]);
        assert!(selections.take_files(paths).is_none());
    }

    #[test]
    fn grants_are_scoped_by_runtime_action_expiry_and_exact_path() {
        let mut selected = Selections::default();
        let path = std::env::temp_dir().join("one file.txt");
        let another = path.with_file_name("different");
        let paths = std::slice::from_ref(&path);
        selected.add_files(paths);
        assert!(Selections::default().take_files(paths).is_none());
        assert!(!selected.permits_dir(&path));
        assert!(selected
            .take_files(&[path.clone(), another.clone()])
            .is_none());
        assert!(selected.take_files(paths).is_some());
        assert!(selected.take_files(paths).is_none());
        selected.choose_dir(path.clone());
        assert!(selected.permits_dir(&path));
        assert!(!selected.permits_dir(&another));
        selected
            .files
            .insert(path.clone(), std::time::Instant::now());
        assert!(selected.take_files(paths).is_none());
    }
}
