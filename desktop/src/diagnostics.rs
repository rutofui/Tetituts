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
    let ms = match at.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i128,
        Err(e) => -(e.duration().as_nanos().div_ceil(1_000_000) as i128),
    };
    format!("{} {body}\n", utc(ms))
}

// Days since 0001-01-01, split into Gregorian cycles. The final day
// of each leap cycle belongs to its last year, hence the two caps.
fn utc(ms: i128) -> String {
    let ms = ms.clamp(-62_135_596_800_000, 253_402_300_799_999);
    let days = ms.div_euclid(86_400_000) + 719_162;
    let centuries = ((days % 146_097) / 36_524).min(3);
    let remainder = days % 146_097 - centuries * 36_524;
    let years = ((remainder % 1461) / 365).min(3);
    let year = 1 + days / 146_097 * 400 + centuries * 100 + remainder / 1461 * 4 + years;
    let mut day = remainder % 1461 - years * 365 + 1;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let mut month = 1;
    for length in [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
    ] {
        if day <= length {
            break;
        }
        month += 1;
        day -= length;
    }
    let time = ms.rem_euclid(86_400_000);
    let hour = time / 3_600_000;
    let minute = time / 60_000 % 60;
    let second = time / 1000 % 60;
    let millis = time % 1000;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn append(dir: &Path, line: &str) -> io::Result<()> {
    if line.len() as u64 > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    crate::profile::private_directory(dir)?;
    let path = dir.join(CURRENT);
    let open = || {
        let mut options = OpenOptions::new();
        options.create(true).read(true).append(true);
        // The folder is private already. Keep each file private on its own too.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&path)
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

static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// A package can carry a different version than this crate, so the app
/// reports the one it was packaged with. Anything unusual is ignored.
pub fn set_version(version: &str) {
    if let Some(version) = plain_version(version) {
        let _ = VERSION.set(version.to_owned());
    }
}

fn plain_version(version: &str) -> Option<&str> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+');
    (matches!(version.len(), 1..=40)
        && version.starts_with(|c: char| c.is_ascii_digit())
        && version.chars().all(plain))
    .then_some(version)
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
        VERSION
            .get()
            .map_or(env!("CARGO_PKG_VERSION"), String::as_str),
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
            Event::Connection { peer, event } => {
                format!("connection peer#{} {event:?}", self.number(peer))
            }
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
