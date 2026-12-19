//! Runtime Tauri tiruan untuk tes perintah, dengan perekam event dan izin OS palsu.

use crate::app_rt::Rt;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use tauri::test::{mock_app, MockRuntime};
use tauri::Manager;
use tetituts::engine::api::{AppState, EngineHandle};
use tetituts::engine::api::{EngineCommand, EngineError, Reply};
use tetituts::ports::PermStatus;
use tetituts::ports::{OsPermissions, PermKind};

pub(crate) fn fixture_state() -> AppState {
    serde_json::from_str(include_str!("../../fixtures/ipc/app_state.json"))
        .expect("valid app_state IPC fixture")
}

type Replier = Box<dyn Fn(&EngineCommand) -> Result<Reply, EngineError> + Send>;

pub struct FakePerms {
    pub status: Mutex<PermStatus>,
    pub requested: Mutex<Vec<PermKind>>,
    pub fail: Mutex<bool>,
}

struct PermsAdapter(Arc<FakePerms>);

impl OsPermissions for PermsAdapter {
    fn status(&self) -> tetituts::ports::PermStatus {
        *self.0.status.lock().unwrap()
    }
    fn request(&self, which: PermKind) -> std::io::Result<()> {
        if *self.0.fail.lock().unwrap() {
            return Err(std::io::Error::other("ditolak"));
        }
        self.0.requested.lock().unwrap().push(which);
        Ok(())
    }
}

pub struct Harness {
    pub app: tauri::App<MockRuntime>,
    pub commands: Arc<Mutex<Vec<EngineCommand>>>,
    pub events: Arc<Mutex<Vec<(String, Value)>>>,
    pub perms: Arc<FakePerms>,
}

impl Harness {
    /// Engine tiruan yang menjawab `Reply::Done` untuk semua perintah.
    pub fn new() -> Self {
        Self::with_reply(|_| Ok(Reply::Done))
    }

    pub fn with_reply(
        f: impl Fn(&EngineCommand) -> Result<Reply, EngineError> + Send + 'static,
    ) -> Self {
        Self::build(Box::new(f), true)
    }

    /// Engine tiruan tanpa kait berbagi (jalur `belum_tersedia`).
    pub fn without_sharing() -> Self {
        Self::build(Box::new(|_| Ok(Reply::Done)), false)
    }

    fn build(f: Replier, sharing: bool) -> Self {
        let replier = f;
        let (engine, rx) = EngineHandle::channel();
        let commands = Arc::new(Mutex::new(Vec::new()));
        let rec = commands.clone();
        std::thread::spawn(move || {
            for call in rx {
                rec.lock().unwrap().push(call.cmd.clone());
                let _ = call.reply.send(replier(&call.cmd));
            }
        });
        let events = Arc::new(Mutex::new(Vec::new()));
        let ev = events.clone();
        let perms = Arc::new(FakePerms {
            status: Mutex::new(PermStatus::uniform(tetituts::ports::PermState::Granted)),
            requested: Mutex::new(Vec::new()),
            fail: Mutex::new(false),
        });
        let rt = Rt {
            engine,
            last_state: Arc::new(Mutex::new(None)),
            perms: crate::app_rt::SharedPerms::new(Box::new(PermsAdapter(perms.clone()))),
            emit: Arc::new(move |name, payload| {
                ev.lock().unwrap().push((name.to_string(), payload))
            }),
            profile_dir: std::env::temp_dir(),
            sharing,
            selections: Default::default(),
            diagnostics: Default::default(),
            startup_notices: Default::default(),
        };
        let app = mock_app();
        app.manage(rt);
        Harness {
            app,
            commands,
            events,
            perms,
        }
    }

    pub fn rt(&self) -> tauri::State<'_, Rt> {
        self.app.state::<Rt>()
    }

    /// Perintah engine yang terekam sejauh ini.
    pub fn sent(&self) -> Vec<EngineCommand> {
        self.commands.lock().unwrap().clone()
    }

    /// State contoh dari fixture beku, dipasang sebagai snapshot terakhir.
    pub fn set_state(&self) -> AppState {
        let state = fixture_state();
        *self.rt().last_state.lock().unwrap() = Some(state.clone());
        state
    }
}
