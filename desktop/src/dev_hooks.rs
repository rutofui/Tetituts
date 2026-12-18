//! Kait uji, hanya dikompilasi dengan fitur Cargo `dev-hooks` (bawaan mati).
//!
//! Berisi: penguraian variabel `TETITUTS_*` (fungsi murni dari pasangan env),
//! penanda `dev-hooks-active.json`, dan perintah `dev_fixtures` (K-5/D-a).
//! Variabel kosong dianggap tidak diatur. `--self-test` bukan bagian modul ini.

use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use tetituts::engine::api::EngineError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sink {
    Native,
    Record,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardKind {
    System,
    Memory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Native,
    Script,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DevHooksEnv {
    pub require_tcc: bool,
    pub sink: Option<Sink>,
    pub record_path: Option<PathBuf>,
    pub record_detail: bool,
    pub clipboard: Option<ClipboardKind>,
    pub clipboard_seed: Option<PathBuf>,
    pub capture_max_secs: Option<u64>,
    pub source: Option<SourceKind>,
    pub script_path: Option<PathBuf>,
    pub latency_log: Option<PathBuf>,
    pub playback_report: Option<PathBuf>,
}

fn parse_bool(name: &str, value: &str) -> Result<bool, String> {
    match value {
        "1" => Ok(true),
        "0" => Ok(false),
        _ => Err(format!("{name} must be 0 or 1 (received \"{value}\")")),
    }
}

fn parse_choice<T: Copy>(name: &str, value: &str, options: &[(&str, T)]) -> Result<T, String> {
    options
        .iter()
        .find(|(key, _)| *key == value)
        .map(|(_, v)| *v)
        .ok_or_else(|| {
            let allowed: Vec<_> = options.iter().map(|(k, _)| *k).collect();
            format!(
                "{name} must be one of {} (received \"{value}\")",
                allowed.join("|")
            )
        })
}

impl DevHooksEnv {
    /// Mengurai pasangan (nama, nilai); hanya `TETITUTS_*` yang dikenal yang dibaca.
    /// Report invalid values and missing companion variables for enabled hooks.
    pub fn from_pairs<I, K, V>(pairs: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let mut hooks = DevHooksEnv::default();
        for (key, value) in pairs {
            let (key, value) = (key.as_ref(), value.as_ref());
            if value.is_empty() {
                continue;
            }
            match key {
                "TETITUTS_REQUIRE_TCC" => hooks.require_tcc = parse_bool(key, value)?,
                "TETITUTS_SINK" => {
                    hooks.sink = Some(parse_choice(
                        key,
                        value,
                        &[("native", Sink::Native), ("record", Sink::Record)],
                    )?)
                }
                "TETITUTS_RECORD_PATH" => hooks.record_path = Some(value.into()),
                "TETITUTS_RECORD_DETAIL" => hooks.record_detail = parse_bool(key, value)?,
                "TETITUTS_CLIPBOARD" => {
                    hooks.clipboard = Some(parse_choice(
                        key,
                        value,
                        &[
                            ("system", ClipboardKind::System),
                            ("memory", ClipboardKind::Memory),
                        ],
                    )?)
                }
                "TETITUTS_CLIPBOARD_SEED" => hooks.clipboard_seed = Some(value.into()),
                "TETITUTS_CAPTURE_MAX_SECS" => {
                    hooks.capture_max_secs = match value.parse::<u64>() {
                        Ok(n) if n > 0 => Some(n),
                        _ => {
                            return Err(format!(
                                "{key} must be a positive integer (received \"{value}\")"
                            ))
                        }
                    }
                }
                "TETITUTS_SOURCE" => {
                    hooks.source = Some(parse_choice(
                        key,
                        value,
                        &[
                            ("native", SourceKind::Native),
                            ("script", SourceKind::Script),
                        ],
                    )?)
                }
                "TETITUTS_SCRIPT_PATH" => hooks.script_path = Some(value.into()),
                "TETITUTS_LATENCY_LOG" => hooks.latency_log = Some(value.into()),
                "TETITUTS_PLAYBACK_REPORT" => hooks.playback_report = Some(value.into()),
                _ => {}
            }
        }
        if hooks.sink == Some(Sink::Record) && hooks.record_path.is_none() {
            return Err("TETITUTS_SINK=record requires TETITUTS_RECORD_PATH".into());
        }
        if hooks.source == Some(SourceKind::Script) && hooks.script_path.is_none() {
            return Err("TETITUTS_SOURCE=script requires TETITUTS_SCRIPT_PATH".into());
        }
        if hooks.playback_report.is_some() && hooks.source != Some(SourceKind::Script) {
            return Err("TETITUTS_PLAYBACK_REPORT requires TETITUTS_SOURCE=script".into());
        }
        if hooks.playback_report.is_some() && hooks.playback_report == hooks.latency_log {
            return Err(
                "Use separate paths for TETITUTS_PLAYBACK_REPORT and TETITUTS_LATENCY_LOG".into(),
            );
        }
        Ok(hooks)
    }

    /// Dari lingkungan proses.
    pub fn from_env() -> Result<Self, String> {
        Self::from_pairs(
            std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))),
        )
    }

    /// Kait yang aktif, nama variabel -> nilai kanonik (isi `hooks` di penanda).
    pub fn active(&self) -> Map<String, Value> {
        let mut map = Map::new();
        let mut put = |k: &str, v: Value| {
            map.insert(k.to_string(), v);
        };
        if self.require_tcc {
            put("TETITUTS_REQUIRE_TCC", json!("1"));
        }
        if let Some(s) = self.sink {
            put(
                "TETITUTS_SINK",
                json!(if s == Sink::Record {
                    "record"
                } else {
                    "native"
                }),
            );
        }
        if let Some(p) = &self.record_path {
            put("TETITUTS_RECORD_PATH", json!(p.to_string_lossy()));
        }
        if self.record_detail {
            put("TETITUTS_RECORD_DETAIL", json!("1"));
        }
        if let Some(c) = self.clipboard {
            put(
                "TETITUTS_CLIPBOARD",
                json!(if c == ClipboardKind::Memory {
                    "memory"
                } else {
                    "system"
                }),
            );
        }
        if let Some(p) = &self.clipboard_seed {
            put("TETITUTS_CLIPBOARD_SEED", json!(p.to_string_lossy()));
        }
        if let Some(n) = self.capture_max_secs {
            put("TETITUTS_CAPTURE_MAX_SECS", json!(n.to_string()));
        }
        if let Some(s) = self.source {
            put(
                "TETITUTS_SOURCE",
                json!(if s == SourceKind::Script {
                    "script"
                } else {
                    "native"
                }),
            );
        }
        if let Some(p) = &self.script_path {
            put("TETITUTS_SCRIPT_PATH", json!(p.to_string_lossy()));
        }
        if let Some(p) = &self.latency_log {
            put("TETITUTS_LATENCY_LOG", json!(p.to_string_lossy()));
        }
        if let Some(p) = &self.playback_report {
            put("TETITUTS_PLAYBACK_REPORT", json!(p.to_string_lossy()));
        }
        map
    }
}

pub const MARKER_FILE: &str = "dev-hooks-active.json";

/// Isi penanda: `{ "version": 1, "pid": n, "hooks": { "<VAR>": "<nilai>" } }`.
pub fn marker_json(pid: u32, hooks: &DevHooksEnv) -> Value {
    json!({ "version": 1, "pid": pid, "hooks": Value::Object(hooks.active()) })
}

/// Menulis penanda secara atomik (berkas sementara + rename) di `dir`.
pub fn write_marker(dir: &Path, pid: u32, hooks: &DevHooksEnv) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(MARKER_FILE);
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut file, &marker_json(pid, hooks))?;
    file.write_all(b"\n")?;
    file.flush()?;
    file.persist(&path).map_err(|e| e.error)?;
    Ok(path)
}

/// Fixture IPC yang disematkan (D-a). `app_state` menjadi `state`; sisanya `events`.
const FIXTURES: &[(&str, &str)] = &[
    (
        "app_state",
        include_str!("../../fixtures/ipc/app_state.json"),
    ),
    (
        "app_state_g3",
        include_str!("../../fixtures/ipc/app_state_g3.json"),
    ),
    (
        "arg_resolve_action",
        include_str!("../../fixtures/ipc/arg_resolve_action.json"),
    ),
    (
        "diagnosis_failed",
        include_str!("../../fixtures/ipc/diagnosis_failed.json"),
    ),
    ("error", include_str!("../../fixtures/ipc/error.json")),
    (
        "event_diagnosis",
        include_str!("../../fixtures/ipc/event_diagnosis.json"),
    ),
    (
        "event_layout_preview",
        include_str!("../../fixtures/ipc/event_layout_preview.json"),
    ),
    (
        "event_notice",
        include_str!("../../fixtures/ipc/event_notice.json"),
    ),
    (
        "event_pairing_prompt",
        include_str!("../../fixtures/ipc/event_pairing_prompt.json"),
    ),
    (
        "event_pairing_review",
        include_str!("../../fixtures/ipc/event_pairing_review.json"),
    ),
    (
        "event_pairing_result",
        include_str!("../../fixtures/ipc/event_pairing_result.json"),
    ),
    (
        "event_state",
        include_str!("../../fixtures/ipc/event_state.json"),
    ),
    (
        "event_transfer",
        include_str!("../../fixtures/ipc/event_transfer.json"),
    ),
    (
        "reply_attempt",
        include_str!("../../fixtures/ipc/reply_attempt.json"),
    ),
    (
        "reply_layout",
        include_str!("../../fixtures/ipc/reply_layout.json"),
    ),
    (
        "reply_offer",
        include_str!("../../fixtures/ipc/reply_offer.json"),
    ),
    ("settings", include_str!("../../fixtures/ipc/settings.json")),
    (
        "settings_default",
        include_str!("../../fixtures/ipc/settings_default.json"),
    ),
];

/// `{ state, events: { "<nama berkas tanpa .json>": <isi>, ... } }`.
pub fn fixtures_value() -> Result<Value, String> {
    let mut state = None;
    let mut events = Map::new();
    for (name, text) in FIXTURES {
        let value: Value =
            serde_json::from_str(text).map_err(|e| format!("fixture {name}.json: {e}"))?;
        if *name == "app_state" {
            state = Some(value);
        } else {
            events.insert((*name).to_string(), value);
        }
    }
    Ok(
        json!({ "state": state.ok_or("Missing app_state.json fixture")?, "events": Value::Object(events) }),
    )
}

#[tauri::command(rename_all = "snake_case")]
pub fn dev_fixtures() -> Result<Value, EngineError> {
    fixtures_value().map_err(|m| EngineError::new("fixture_tidak_valid", m))
}

// ---------------------------------------------------------------- adaptor uji

use std::fs::File;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tetituts::engine::api::{AppState, EngineConfig, FocusMode};
use tetituts::lease::{Control, Input};
use tetituts::ports::{Adapters, InputSink, SinkCaps, SourceCaps};
use tetituts::proto::MonitorInfo;
use tetituts::testkit::{MemoryClipboard, RecordingSink, ScriptedSource, SourceHandle};

/// `RecordingSink` yang juga menulis JSONL (`seq`, `kind`, `t_ns`; `code` bila DETAIL).
/// Tidak pernah menulis isi clipboard atau teks.
struct Recorder {
    inner: RecordingSink,
    out: Arc<Mutex<File>>,
    detail: bool,
    seq: u64,
}

impl InputSink for Recorder {
    fn caps(&self) -> SinkCaps {
        self.inner.caps()
    }
    fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
        self.inner.set_monitors(monitors);
    }
    fn dispatch(&mut self, input: Input) -> io::Result<()> {
        self.inner.dispatch(input)?;
        self.seq += 1;
        let (kind, code) = match input {
            Input::Down(c) | Input::Up(c) => {
                let (device, code) = match c {
                    Control::Key(n) => ("key", n),
                    Control::Button(n) => ("button", n),
                };
                let edge = if matches!(input, Input::Down(_)) {
                    "down"
                } else {
                    "up"
                };
                (format!("{device}_{edge}"), Some(code))
            }
            Input::Motion { .. } => ("motion".to_string(), None),
            Input::Scroll { .. } => ("scroll".to_string(), None),
            Input::MoveTo { .. } => ("move_to".to_string(), None),
        };
        let mut line = json!({
            "seq": self.seq,
            "kind": kind,
            "t_ns": tetituts::engine::control::host_monotonic_ns(),
        });
        if let (true, Some(code)) = (self.detail, code) {
            line["code"] = json!(code);
        }
        // Galat tulis rekaman tidak boleh mengganggu jalur kendali.
        let _ = writeln!(self.out.lock().unwrap_or_else(|e| e.into_inner()), "{line}");
        Ok(())
    }
    fn unsupported_count(&self) -> u64 {
        self.inner.unsupported_count()
    }
    fn cleanup_pending(&self) -> bool {
        self.inner.cleanup_pending()
    }
    fn finish_cleanup(&mut self) -> io::Result<()> {
        self.inner.finish_cleanup()
    }
}

/// Satu event per baris: `down|up key|button <kode>`, `motion <dx> <dy>`, `scroll <dx> <dy>`;
/// `#` komentar.
fn parse_script(text: &str) -> Result<Vec<(Duration, Input)>, String> {
    let mut offset = Duration::ZERO;
    let mut events = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let bad = || format!("Script line {}: unrecognized format", n + 1);
        let words: Vec<&str> = line.split_whitespace().collect();
        let num = |s: &str| s.parse::<i32>().map_err(|_| bad());
        if let ["wait-us", micros] = words[..] {
            let delay = Duration::from_micros(micros.parse().map_err(|_| bad())?);
            offset = offset
                .checked_add(delay)
                .filter(|d| *d <= Duration::from_secs(3600))
                .ok_or_else(bad)?;
            continue;
        }
        events.push((
            offset,
            match words[..] {
                [edge @ ("down" | "up"), dev @ ("key" | "button"), code] => {
                    let code = code.parse::<u16>().map_err(|_| bad())?;
                    let control = if dev == "key" {
                        Control::Key(code)
                    } else {
                        Control::Button(code)
                    };
                    if edge == "down" {
                        Input::Down(control)
                    } else {
                        Input::Up(control)
                    }
                }
                ["motion", dx, dy] => Input::Motion {
                    dx: num(dx)?,
                    dy: num(dy)?,
                },
                ["scroll", dx, dy] => Input::Scroll {
                    dx: num(dx)?,
                    dy: num(dy)?,
                },
                _ => return Err(bad()),
            },
        ));
    }
    Ok(events)
}

/// Isi awal clipboard memori: bila tiap baris berkas adalah path berkas yang ada,
/// daftar berkas; selain itu teks seluruh berkas.
fn seeded_clipboard(seed: Option<&Path>) -> Result<MemoryClipboard, String> {
    let Some(path) = seed else {
        return Ok(MemoryClipboard::new());
    };
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Could not read TETITUTS_CLIPBOARD_SEED ({:?})", e.kind()))?;
    let files: Vec<PathBuf> = text.lines().map(PathBuf::from).collect();
    Ok(
        if !files.is_empty() && files.iter().all(|f| f.is_absolute() && f.exists()) {
            MemoryClipboard::with_files(files)
        } else {
            MemoryClipboard::with_text(&text)
        },
    )
}

/// Memasang kait uji: mengganti sink/clipboard/sumber dengan testkit sesuai env dan
/// mengisi `cfg.hooks`. Mengembalikan kait state yang memutar skrip sumber begitu fokus
/// berpindah ke peer (lease belum ada saat capture mulai, jadi tidak diputar saat start).
pub fn install(
    hooks: &DevHooksEnv,
    adapters: &mut Adapters,
    cfg: &mut EngineConfig,
) -> Result<Option<crate::runtime::StateHook>, String> {
    cfg.hooks.latency_log = hooks.latency_log.clone();
    cfg.hooks.capture_max_secs = hooks.capture_max_secs;
    if hooks.sink == Some(Sink::Record) {
        let path = hooks.record_path.as_ref().ok_or("Missing RECORD_PATH")?;
        let file =
            File::create(path).map_err(|e| format!("TETITUTS_RECORD_PATH: {:?}", e.kind()))?;
        adapters.sink = Box::new(Recorder {
            inner: RecordingSink::new(),
            out: Arc::new(Mutex::new(file)),
            detail: hooks.record_detail,
            seq: 0,
        });
    }
    if hooks.clipboard == Some(ClipboardKind::Memory) {
        adapters.clipboard = Box::new(seeded_clipboard(hooks.clipboard_seed.as_deref())?);
    }
    if hooks.source != Some(SourceKind::Script) {
        return Ok(None);
    }
    let path = hooks.script_path.as_ref().ok_or("Missing SCRIPT_PATH")?;
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Could not read TETITUTS_SCRIPT_PATH ({:?})", e.kind()))?;
    let script = parse_script(&text)?;
    let (source, handle) = ScriptedSource::pair(
        SourceCaps {
            pointer_observe: true,
            barriers: false,
        },
        Vec::new(),
    );
    adapters.source = Box::new(source);
    cfg.controller = true;
    let report = match (&hooks.playback_report, &hooks.latency_log) {
        (Some(path), _) => Some(File::create_new(path)),
        (None, Some(path)) => {
            let mut name = path.as_os_str().to_owned();
            name.push(".playback.json");
            Some(File::create(name))
        }
        (None, None) => None,
    };
    let mut report = report
        .transpose()
        .map_err(|e| format!("Playback report: {:?}", e.kind()))?;
    let mut pending = Some(script);
    Ok(Some(Box::new(move |state: &AppState| {
        if state.focus.mode == FocusMode::Remote {
            if let Some(epoch) = handle.playback_epoch() {
                if let Some(script) = pending.take() {
                    let handle = handle.clone();
                    let report = report.take();
                    std::thread::spawn(move || {
                        let metrics = playback(&script, &handle, epoch);
                        if let Some(report) = report {
                            if let Err(err) = serde_json::to_writer(report, &metrics) {
                                eprintln!("Playback report: {}", err);
                            }
                        }
                    });
                }
            }
        }
    })))
}

fn playback(script: &[(Duration, Input)], handle: &SourceHandle, epoch: Instant) -> Value {
    let start_ns = tetituts::engine::control::host_monotonic_ns();
    let start = Instant::now();
    let mut admitted = 0;
    let mut max_late = Duration::ZERO;
    let mut status = "complete";
    'events: for &(offset, input) in script {
        let due = start + offset;
        loop {
            if handle.playback_epoch() != Some(epoch) {
                status = "cancelled";
                break 'events;
            }
            let now = Instant::now();
            if now < due {
                std::thread::sleep((due - now).min(Duration::from_millis(5)));
                continue;
            }
            if now - due > Duration::from_secs(1) {
                status = "deadline";
                break 'events;
            }
            match handle.try_playback(epoch, input) {
                Ok(()) => {
                    admitted += 1;
                    max_late = max_late.max(due.elapsed());
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_micros(100));
                }
                Err(_) => {
                    status = "cancelled";
                    break 'events;
                }
            }
        }
    }
    json!({"status": status, "scheduled": script.len(), "admitted": admitted,
        "start_mono_ns": start_ns, "end_mono_ns": tetituts::engine::control::host_monotonic_ns(),
        "paced_intervals": script.windows(2).filter(|w| w[0].0 < w[1].0).count(),
        "backlog": handle.backlog(), "jitter_max_ns": max_late.as_nanos() as u64})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(pairs: &[(&str, &str)]) -> Result<DevHooksEnv, String> {
        DevHooksEnv::from_pairs(pairs.iter().copied())
    }

    #[test]
    fn empty_environment_gives_inactive_hooks() {
        let h = parse(&[("PATH", "/bin"), ("TETITUTS_UNKNOWN", "x")]).unwrap();
        assert_eq!(h, DevHooksEnv::default());
        assert!(h.active().is_empty());
    }

    #[test]
    fn parses_every_variable() {
        let h = parse(&[
            ("TETITUTS_REQUIRE_TCC", "1"),
            ("TETITUTS_SINK", "record"),
            ("TETITUTS_RECORD_PATH", "/tmp/rec.jsonl"),
            ("TETITUTS_RECORD_DETAIL", "1"),
            ("TETITUTS_CLIPBOARD", "memory"),
            ("TETITUTS_CLIPBOARD_SEED", "/tmp/seed"),
            ("TETITUTS_CAPTURE_MAX_SECS", "30"),
            ("TETITUTS_SOURCE", "script"),
            ("TETITUTS_SCRIPT_PATH", "/tmp/script"),
            ("TETITUTS_LATENCY_LOG", "/tmp/lat.log"),
        ])
        .unwrap();
        assert!(h.require_tcc && h.record_detail);
        assert_eq!(h.sink, Some(Sink::Record));
        assert_eq!(h.record_path, Some(PathBuf::from("/tmp/rec.jsonl")));
        assert_eq!(h.clipboard, Some(ClipboardKind::Memory));
        assert_eq!(h.clipboard_seed, Some(PathBuf::from("/tmp/seed")));
        assert_eq!(h.capture_max_secs, Some(30));
        assert_eq!(h.source, Some(SourceKind::Script));
        assert_eq!(h.script_path, Some(PathBuf::from("/tmp/script")));
        assert_eq!(h.latency_log, Some(PathBuf::from("/tmp/lat.log")));
        assert_eq!(h.active().len(), 10);
    }

    #[test]
    fn invalid_values_are_clear_errors() {
        for (k, v) in [
            ("TETITUTS_REQUIRE_TCC", "yes"),
            ("TETITUTS_RECORD_DETAIL", "2"),
            ("TETITUTS_SINK", "file"),
            ("TETITUTS_CLIPBOARD", "x"),
            ("TETITUTS_SOURCE", "x"),
            ("TETITUTS_CAPTURE_MAX_SECS", "0"),
            ("TETITUTS_CAPTURE_MAX_SECS", "-1"),
            ("TETITUTS_CAPTURE_MAX_SECS", "abc"),
        ] {
            let err = parse(&[(k, v)]).unwrap_err();
            assert!(err.contains(k), "galat harus menyebut {k}: {err}");
        }
    }

    #[test]
    fn companion_variables_are_required() {
        assert!(parse(&[("TETITUTS_SINK", "record")])
            .unwrap_err()
            .contains("RECORD_PATH"));
        assert!(parse(&[("TETITUTS_SOURCE", "script")])
            .unwrap_err()
            .contains("SCRIPT_PATH"));
        assert!(parse(&[("TETITUTS_SINK", "native"), ("TETITUTS_SOURCE", "native")]).is_ok());
    }

    #[test]
    fn empty_values_count_as_unset() {
        let h = parse(&[("TETITUTS_SINK", ""), ("TETITUTS_REQUIRE_TCC", "")]).unwrap();
        assert_eq!(h, DevHooksEnv::default());
    }

    #[test]
    fn marker_is_written_atomically_with_pid_and_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("profiles").join("a");
        let hooks = parse(&[("TETITUTS_CLIPBOARD", "memory")]).unwrap();
        let path = write_marker(&sub, 4242, &hooks).unwrap();
        assert_eq!(path, sub.join("dev-hooks-active.json"));
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["pid"], 4242);
        assert_eq!(value["hooks"]["TETITUTS_CLIPBOARD"], "memory");
        // tidak ada berkas sementara tersisa
        let names: Vec<_> = std::fs::read_dir(&sub)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1);
        // menimpa penanda lama
        write_marker(&sub, 7, &DevHooksEnv::default()).unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["pid"], 7);
        assert!(value["hooks"].as_object().unwrap().is_empty());
    }

    #[test]
    fn embedded_fixtures_match_fixture_directory() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/ipc");
        let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter_map(|n| n.strip_suffix(".json").map(str::to_string))
            .collect();
        on_disk.sort();
        let mut embedded: Vec<String> = FIXTURES.iter().map(|(n, _)| n.to_string()).collect();
        embedded.sort();
        assert_eq!(
            embedded, on_disk,
            "daftar sematan dev_hooks.rs harus sama dengan fixtures/ipc"
        );
        for (name, text) in FIXTURES {
            let disk = std::fs::read_to_string(dir.join(format!("{name}.json"))).unwrap();
            assert_eq!(*text, disk, "{name}.json");
        }
    }

    #[test]
    fn fixtures_value_has_state_and_all_other_files_as_events() {
        let v = fixtures_value().unwrap();
        let app_state: Value = serde_json::from_str(FIXTURES[0].1).unwrap();
        assert_eq!(v["state"], app_state);
        let events = v["events"].as_object().unwrap();
        assert_eq!(events.len(), FIXTURES.len() - 1);
        assert!(!events.contains_key("app_state"));
        assert!(events.contains_key("event_state") && events.contains_key("reply_offer"));
        assert_eq!(v.as_object().unwrap().len(), 2);
    }

    #[test]
    fn script_parser_reads_all_event_kinds_and_rejects_junk() {
        let text = "# komentar\ndown key 4\nwait-us 1500\nup button 1  # akhir\nmotion 3 -2\nscroll 0 120\n";
        let events = parse_script(text).unwrap();
        assert_eq!(events.len(), 4);
        assert_eq!(events[1].0, Duration::from_micros(1500));
        assert!(parse_script("wait-us 3600000001").is_err());
        assert!(matches!(events[0].1, Input::Down(Control::Key(4))));
        assert!(matches!(events[2].1, Input::Motion { dx: 3, dy: -2 }));
        assert!(parse_script("press key 4").unwrap_err().contains("line 1"));
        assert!(parse_script("down key 99999").is_err());
    }

    fn testkit_adapters() -> Adapters {
        use tetituts::testkit::{FixedMonitors, GrantedPermissions, ManualSession, NoPower};
        Adapters {
            sink: Box::new(RecordingSink::new()),
            source: Box::new(ScriptedSource::observing()),
            monitors: Box::new(FixedMonitors::single()),
            clipboard: Box::new(MemoryClipboard::new()),
            session: Box::new(ManualSession::new()),
            permissions: Box::new(GrantedPermissions::new()),
            power: Box::new(NoPower),
            ble: None,
        }
    }

    fn cfg() -> EngineConfig {
        EngineConfig::new("t", 0, "", "/r".into(), "/c".into())
    }

    #[test]
    fn install_without_hooks_changes_nothing() {
        let mut adapters = testkit_adapters();
        let mut cfg = cfg();
        let hook = install(&DevHooksEnv::default(), &mut adapters, &mut cfg).unwrap();
        assert!(hook.is_none());
        assert!(!cfg.controller);
        assert!(cfg.hooks.latency_log.is_none() && cfg.hooks.capture_max_secs.is_none());
    }

    #[test]
    fn record_sink_writes_jsonl_without_codes_unless_detail() {
        for detail in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("rec.jsonl");
            let hooks = parse(&[
                ("TETITUTS_SINK", "record"),
                ("TETITUTS_RECORD_PATH", path.to_str().unwrap()),
                ("TETITUTS_RECORD_DETAIL", if detail { "1" } else { "0" }),
                ("TETITUTS_CAPTURE_MAX_SECS", "9"),
                ("TETITUTS_LATENCY_LOG", "/tmp/lat.log"),
            ])
            .unwrap();
            let mut adapters = testkit_adapters();
            let mut cfg = cfg();
            install(&hooks, &mut adapters, &mut cfg).unwrap();
            adapters
                .sink
                .dispatch(Input::Down(Control::Key(4)))
                .unwrap();
            adapters
                .sink
                .dispatch(Input::Motion { dx: 1, dy: 1 })
                .unwrap();
            let lines: Vec<Value> = std::fs::read_to_string(&path)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            assert_eq!(lines.len(), 2);
            assert_eq!(lines[0]["kind"], "key_down");
            assert_eq!(lines[1]["seq"], 2);
            assert_eq!(lines[0].get("code").is_some(), detail);
            assert_eq!(cfg.hooks.capture_max_secs, Some(9));
            assert_eq!(
                cfg.hooks.latency_log.as_deref(),
                Some(Path::new("/tmp/lat.log"))
            );
        }
    }

    #[test]
    fn script_source_makes_controller_and_plays_once_on_remote_focus() {
        check_script_playback_report(true);
    }

    #[test]
    fn script_source_reports_pacing_without_trace_logging() {
        check_script_playback_report(false);
    }

    fn check_script_playback_report(trace: bool) {
        use std::sync::mpsc::sync_channel;
        use tetituts::ports::{CaptureMode, Captured};

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("s.txt");
        let (path_var, output, report_path) = if trace {
            (
                "TETITUTS_LATENCY_LOG",
                dir.path().join("a.lat"),
                dir.path().join("a.lat.playback.json"),
            )
        } else {
            let report = dir.path().join("playback.json");
            ("TETITUTS_PLAYBACK_REPORT", report.clone(), report)
        };
        std::fs::write(&script, "motion 1 1\nwait-us 5000\nmotion -1 -1\n").unwrap();
        let hooks = parse(&[
            ("TETITUTS_SOURCE", "script"),
            ("TETITUTS_SCRIPT_PATH", script.to_str().unwrap()),
            (path_var, output.to_str().unwrap()),
        ])
        .unwrap();
        let mut adapters = testkit_adapters();
        let mut cfg = cfg();
        let mut hook = install(&hooks, &mut adapters, &mut cfg).unwrap().unwrap();
        assert!(cfg.controller);
        assert_eq!(cfg.hooks.latency_log.is_some(), trace);
        let (tx, rx) = sync_channel(4);
        let ctl = adapters.source.start(tx).unwrap();
        let mut state: AppState = serde_json::from_str(FIXTURES[0].1).unwrap();
        state.focus.mode = FocusMode::Local;
        hook(&state);
        assert!(rx.try_recv().is_err());
        ctl.set_mode(CaptureMode::Suppress).unwrap();
        state.focus.mode = FocusMode::Remote;
        hook(&state);
        hook(&state);
        for dx in [1, -1] {
            assert!(matches!(rx.recv_timeout(Duration::from_secs(2)).unwrap(),
                Captured::Input { input: Input::Motion { dx: x, .. }, .. } if x == dx));
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        let report: Value = loop {
            if let Ok(report) = serde_json::from_slice(&std::fs::read(&report_path).unwrap()) {
                break report;
            }
            assert!(Instant::now() < deadline, "missing playback report");
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(report["scheduled"], 2);
        assert_eq!(report["admitted"], 2);
        assert_eq!(report["status"], "complete");
        assert_eq!(report["paced_intervals"], 1);
        assert!(report["jitter_max_ns"].is_u64());
        assert_eq!(report["backlog"], 0);
        assert!(rx.try_recv().is_err());
        let bad = parse(&[
            ("TETITUTS_SOURCE", "script"),
            ("TETITUTS_SCRIPT_PATH", "/tidak/ada"),
        ])
        .unwrap();
        assert!(install(&bad, &mut testkit_adapters(), &mut cfg).is_err());
    }

    #[test]
    fn playback_bounds_saturation_and_cancels_after_regrant() {
        use std::sync::mpsc::sync_channel;
        use tetituts::ports::{CaptureMode, InputSource};

        let mut source = ScriptedSource::observing();
        let handle = source.handle();
        let (tx, rx) = sync_channel(1);
        let control = source.start(tx).unwrap();
        control.set_mode(CaptureMode::Suppress).unwrap();
        let epoch = handle.playback_epoch().unwrap();
        let input = Input::Motion { dx: 1, dy: 1 };
        let script = vec![(Duration::ZERO, input); 2];
        let report = playback(&script, &handle, epoch);
        assert_eq!(report["status"], "deadline");
        assert_eq!(report["admitted"], 1);
        assert_eq!(report["backlog"], 0);
        assert!(rx.try_recv().is_ok());
        control.release(None, None).unwrap();
        control.set_mode(CaptureMode::Suppress).unwrap();
        let report = playback(&script, &handle, epoch);
        assert_eq!(report["status"], "cancelled");
        assert_eq!(report["admitted"], 0);
        assert!(rx.try_recv().is_err());
        let report = playback(&script[..1], &handle, handle.playback_epoch().unwrap());
        assert_eq!(report["status"], "complete");
        assert_eq!(report["admitted"], 1);
    }

    #[test]
    fn memory_clipboard_seed_is_text_or_file_list() {
        let dir = tempfile::tempdir().unwrap();
        let seed = dir.path().join("seed.txt");
        std::fs::write(&seed, "halo").unwrap();
        assert!(seeded_clipboard(Some(&seed)).is_ok());
        assert!(seeded_clipboard(Some(&dir.path().join("hilang"))).is_err());
        assert!(seeded_clipboard(None).is_ok());
    }
}
