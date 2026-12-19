//! The writer owns all file I/O. Only the closed event vocabulary reaches disk.
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
pub mod report;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};
use tetituts::engine::{
    api::EngineEvent,
    diagnostics::{Diagnostics, Event, NoticeCode},
};
use tetituts::ports::TapEvent;
use tetituts::proto::DeviceId;

#[cfg(test)]
mod tests;

const CURRENT: &str = "current.log";
const PREVIOUS: &str = "previous.log";
const LIMIT: u64 = 1024 * 1024;

#[derive(Clone, Default)]
pub struct Log {
    pub sender: Diagnostics,
    history: Arc<Mutex<History>>,
}

impl Log {
    pub fn start(dir: PathBuf) -> Self {
        let (sender, events, dropped) = Diagnostics::channel();
        let history = Arc::new(Mutex::new(History::default()));
        let writer = history.clone();
        let _ = std::thread::Builder::new()
            .name("local-diagnostics".into())
            .spawn(move || {
                write_events(&dir, events, &dropped, &writer);
            });
        Self { sender, history }
    }
    pub fn observe(&self, event: &EngineEvent) {
        match event {
            EngineEvent::Notice { code, .. } => {
                let code = NoticeCode::classify(code);
                self.history
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .notice(code);
                self.sender.record(Event::Notice(code));
            }
            EngineEvent::State(s) => {
                let mut history = self.history.lock().unwrap_or_else(|e| e.into_inner());
                for p in &s.peers {
                    history.peers.number(p.id);
                }
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct History {
    peers: Peers,
    notices: VecDeque<NoticeCode>,
    // Mirror only lines this process wrote. Never trust arbitrary file contents.
    tail: VecDeque<String>,
}
impl History {
    fn notice(&mut self, code: NoticeCode) {
        if self.notices.len() == 12 {
            self.notices.pop_front();
        }
        self.notices.push_back(code);
    }
    fn save(history: &Mutex<Self>, dir: &Path, line: String) -> io::Result<()> {
        append(dir, &line)?;
        let mut h = history.lock().unwrap_or_else(|e| e.into_inner());
        if h.tail.len() == 48 {
            h.tail.pop_front();
        }
        h.tail.push_back(line);
        Ok(())
    }
}

fn write_events(
    dir: &Path,
    events: impl IntoIterator<Item = (SystemTime, Event)>,
    dropped: &std::sync::atomic::AtomicUsize,
    history: &Mutex<History>,
) {
    let mut failed = 0usize;
    for (at, event) in events {
        let n = dropped.swap(0, Ordering::Relaxed).saturating_add(failed);
        failed = 0;
        if n > 0 && History::save(history, dir, line(at, format!("dropped {n}"))).is_err() {
            failed = n;
        }
        let body = history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .peers
            .render(event);
        if History::save(history, dir, line(at, body)).is_err() {
            failed = failed.saturating_add(1);
        }
    }
}
fn line(at: SystemTime, body: String) -> String {
    format!(
        "{} {body}\n",
        at.duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    )
}

fn append(dir: &Path, line: &str) -> io::Result<()> {
    if line.len() as u64 > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    crate::profile::private_directory(dir)?;
    let path = dir.join(CURRENT);
    let open = || {
        OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)
    };
    let mut file = open()?;
    file.try_lock()?;
    if file.metadata()?.len() > LIMIT - line.len() as u64 {
        fs::rename(&path, dir.join(PREVIOUS))?;
        file = open()?;
        file.try_lock()?;
        if file.metadata()?.len() > LIMIT - line.len() as u64 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
    }
    file.write_all(line.as_bytes())
}

fn build() -> String {
    let flavor = if cfg!(feature = "dev-hooks") {
        "dev-hooks"
    } else if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    format!(
        "{} {} {flavor}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS
    )
}

#[derive(Default)]
struct Peers(HashMap<DeviceId, usize>);
impl Peers {
    fn number(&mut self, peer: DeviceId) -> usize {
        let next = self.0.len() + 1;
        *self.0.entry(peer).or_insert(next)
    }
    fn render(&mut self, event: Event) -> String {
        match event {
            Event::Start => format!("start {}", build()),
            Event::Roles {
                controller,
                listening,
                shared,
            } => format!("roles controller={controller} listening={listening} shared={shared}"),
            Event::Permissions(p) => format!("permissions {p:?}"),
            Event::Session { peer, up, class } => format!(
                "session peer#{} {} {class:?}",
                self.number(peer),
                if up { "up" } else { "down" }
            ),
            Event::Lease {
                peer,
                incoming,
                outcome,
            } => format!(
                "lease peer#{} {} {outcome:?}",
                self.number(peer),
                if incoming { "in" } else { "out" }
            ),
            Event::Edge { outcome, blocked } => match blocked {
                Some(reason) => format!("edge Blocked {reason:?}"),
                None => format!("edge {outcome:?}"),
            },
            Event::Capture(state) => format!("capture {state:?}"),
            Event::Mode(mode) => format!("mode {mode:?}"),
            Event::ForceLocal(why) => format!("force_local {why:?}"),
            Event::HeldBlocked {
                tracked,
                physical,
                summary,
            } => format!(
                "edge Blocked Held tracked={tracked} physical={physical:?} summary={summary:?}"
            ),
            Event::Tap(TapEvent::Disabled) => "tap_disabled".into(),
            Event::Tap(TapEvent::Enabled) => "tap_enabled".into(),
            Event::Tap(TapEvent::StaleAdded(count)) => format!("stale_added count={count}"),
            Event::Tap(TapEvent::StaleReleased(count)) => format!("stale_released count={count}"),
            Event::Tap(TapEvent::SuppressBlocked {
                local,
                remote,
                summary,
            }) => format!("suppress_blocked local={local} remote={remote} {summary:?}"),
            Event::Shortcut => "shortcut".into(),
            Event::BringHere => "bring_here".into(),
            Event::TakeOver => "take_over".into(),
            Event::Error(kind) => format!("error {kind:?}"),
            Event::CommandFailed => "command_failed".into(),
            Event::Notice(code) => format!("notice {}", code.get()),
        }
    }
}
