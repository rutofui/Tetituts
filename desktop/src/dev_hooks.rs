//! Kait uji (K-9), hanya dikompilasi dengan fitur Cargo `dev-hooks` (bawaan mati).
//!
//! Berisi: penguraian variabel `TETITUTS_*` (fungsi murni dari pasangan env),
//! penanda `dev-hooks-active.json`, dan perintah `dev_fixtures` (K-5/D-a).
//! Variabel kosong dianggap tidak diatur. `--self-test` bukan bagian modul ini (WS-40).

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
}

fn parse_bool(name: &str, value: &str) -> Result<bool, String> {
    match value {
        "1" => Ok(true),
        "0" => Ok(false),
        _ => Err(format!("{name} harus 1 atau 0 (diterima \"{value}\")")),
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
                "{name} harus salah satu dari {} (diterima \"{value}\")",
                allowed.join("|")
            )
        })
}

impl DevHooksEnv {
    /// Mengurai pasangan (nama, nilai); hanya `TETITUTS_*` yang dikenal yang dibaca.
    /// Nilai tidak sah, atau kait yang membutuhkan variabel pendamping, = galat jelas.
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
                                "{key} harus bilangan bulat > 0 (diterima \"{value}\")"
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
                _ => {}
            }
        }
        if hooks.sink == Some(Sink::Record) && hooks.record_path.is_none() {
            return Err("TETITUTS_SINK=record membutuhkan TETITUTS_RECORD_PATH".into());
        }
        if hooks.source == Some(SourceKind::Script) && hooks.script_path.is_none() {
            return Err("TETITUTS_SOURCE=script membutuhkan TETITUTS_SCRIPT_PATH".into());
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
        json!({ "state": state.ok_or("fixture app_state.json hilang")?, "events": Value::Object(events) }),
    )
}

#[tauri::command(rename_all = "snake_case")]
pub fn dev_fixtures() -> Result<Value, EngineError> {
    fixtures_value().map_err(|m| EngineError::new("fixture_tidak_valid", m))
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
}
