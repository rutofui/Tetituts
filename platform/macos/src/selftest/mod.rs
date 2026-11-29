//! Pustaka uji-diri (K-9, K-LAPORAN; fitur `dev-hooks`). BEKU setelah WS-01: WS-20/WS-21 mengisi
//! `input.rs` dan `clipboard.rs` TANPA mengubah berkas ini maupun biner `tetituts-selftest`.
//!
//! Dipakai biner `tetituts-selftest` dan biner desktop (WS-40) lewat `selftest::run`, di thread utama.
//! Format laporan: `{"version":1,"mode":"<mode>","actions":[{"name","status":"pass|fail|skip","detail"}]}`
//! (docs/kontrak/laporan-uji-diri.md). Laporan ditulis atomik (`<berkas>.tmp` lalu rename).
//! Dengan `TETITUTS_REQUIRE_TCC=1`, izin yang hilang dilaporkan `fail` (bukan `skip`).

pub mod clipboard;
pub mod input;

use serde_json::json;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::str::FromStr;

/// Mode `--self-test` yang dilayani pustaka ini.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Input,
    Capture,
    Clipboard,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Input => "input",
            Mode::Capture => "capture",
            Mode::Clipboard => "clipboard",
        }
    }
}

impl FromStr for Mode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "input" => Ok(Mode::Input),
            "capture" => Ok(Mode::Capture),
            "clipboard" => Ok(Mode::Clipboard),
            other => Err(format!("mode uji-diri tidak dikenal: {other}")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Pass,
    Fail,
    Skip,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Pass => "pass",
            Status::Fail => "fail",
            Status::Skip => "skip",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub name: String,
    pub status: Status,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub mode: String,
    pub actions: Vec<Action>,
}

/// `TETITUTS_REQUIRE_TCC` bernilai persis "1" (murni; mudah dites).
fn require_tcc_value(v: Option<&str>) -> bool {
    v == Some("1")
}

/// Apakah izin yang hilang harus `fail` (bukan `skip`): env `TETITUTS_REQUIRE_TCC` == "1".
pub fn require_tcc() -> bool {
    require_tcc_value(std::env::var("TETITUTS_REQUIRE_TCC").ok().as_deref())
}

impl Report {
    pub fn new(mode: &str) -> Report {
        Report {
            mode: mode.to_string(),
            actions: Vec::new(),
        }
    }

    fn push(&mut self, name: &str, status: Status, detail: impl Into<String>) {
        self.actions.push(Action {
            name: name.to_string(),
            status,
            detail: detail.into(),
        });
    }

    pub fn pass(&mut self, name: &str, detail: impl Into<String>) {
        self.push(name, Status::Pass, detail);
    }

    pub fn fail(&mut self, name: &str, detail: impl Into<String>) {
        self.push(name, Status::Fail, detail);
    }

    pub fn skip(&mut self, name: &str, detail: impl Into<String>) {
        self.push(name, Status::Skip, detail);
    }

    /// Izin hilang: `skip`, atau `fail` bila `require_tcc()`.
    pub fn missing_permission(&mut self, name: &str, detail: impl Into<String>) {
        self.missing_permission_with(require_tcc(), name, detail);
    }

    fn missing_permission_with(&mut self, require: bool, name: &str, detail: impl Into<String>) {
        let status = if require { Status::Fail } else { Status::Skip };
        self.push(name, status, detail);
    }

    pub fn has_fail(&self) -> bool {
        self.actions.iter().any(|a| a.status == Status::Fail)
    }

    /// JSON K-LAPORAN (satu baris).
    pub fn to_json(&self) -> String {
        let actions: Vec<_> = self
            .actions
            .iter()
            .map(|a| json!({"name": a.name, "status": a.status.as_str(), "detail": a.detail}))
            .collect();
        json!({"version": 1, "mode": self.mode, "actions": actions}).to_string()
    }

    /// Tulis ke `<path>.tmp` lalu `rename` ke `path` (atomik pada volume yang sama).
    pub fn write_atomic(&self, path: &Path) -> io::Result<()> {
        let mut tmp: OsString = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = Path::new(&tmp);
        let result = (|| {
            let mut f = std::fs::File::create(tmp)?;
            f.write_all(self.to_json().as_bytes())?;
            f.write_all(b"\n")?;
            f.sync_all()?;
            drop(f);
            std::fs::rename(tmp, path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(tmp);
        }
        result
    }
}

/// Jalankan satu mode dan tulis laporan. Kode keluar: 0 tanpa `fail`, 1 ada `fail`, 3 laporan gagal
/// ditulis. Harus dipanggil di thread utama.
pub fn run(mode: Mode, report: &Path) -> i32 {
    let mut r = Report::new(mode.as_str());
    match mode {
        Mode::Input => input::run_input(&mut r),
        Mode::Capture => input::run_capture(&mut r),
        Mode::Clipboard => clipboard::run_clipboard(&mut r),
    }
    finish(r, report)
}

fn finish(mut r: Report, report: &Path) -> i32 {
    if r.actions.is_empty() {
        r.fail("selftest", "titik masuk tidak menghasilkan aksi");
    }
    if let Err(e) = r.write_atomic(report) {
        eprintln!("gagal menulis laporan {}: {e}", report.display());
        return 3;
    }
    if r.has_fail() {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tetituts-s1-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn mode_parse_roundtrip() {
        for m in [Mode::Input, Mode::Capture, Mode::Clipboard] {
            assert_eq!(m.as_str().parse::<Mode>(), Ok(m));
        }
        assert!("ui".parse::<Mode>().is_err());
        assert!("".parse::<Mode>().is_err());
    }

    #[test]
    fn require_tcc_value_is_exactly_one() {
        assert!(require_tcc_value(Some("1")));
        for v in [None, Some(""), Some("0"), Some("true"), Some("11")] {
            assert!(!require_tcc_value(v), "{v:?}");
        }
    }

    #[test]
    fn missing_permission_skips_or_fails() {
        let mut r = Report::new("input");
        r.missing_permission_with(false, "a", "tanpa izin");
        r.missing_permission_with(true, "b", "tanpa izin");
        assert_eq!(r.actions[0].status, Status::Skip);
        assert_eq!(r.actions[1].status, Status::Fail);
        assert!(r.has_fail());
    }

    #[test]
    fn json_matches_k_laporan() {
        let mut r = Report::new("input");
        r.pass("click", "ok");
        r.fail("type", "gagal \"x\"");
        r.skip("capture-tap", "izin");
        let v: Value = serde_json::from_str(&r.to_json()).unwrap();
        assert_eq!(v["version"], 1);
        assert_eq!(v["mode"], "input");
        let a = v["actions"].as_array().unwrap();
        assert_eq!(a.len(), 3);
        assert_eq!(
            a[0],
            serde_json::json!({"name":"click","status":"pass","detail":"ok"})
        );
        assert_eq!(a[1]["status"], "fail");
        assert_eq!(a[1]["detail"], "gagal \"x\"");
        assert_eq!(a[2]["status"], "skip");
    }

    #[test]
    fn write_atomic_leaves_no_tmp_and_overwrites() {
        let dir = scratch("atomic");
        let path = dir.join("r.json");
        let mut r = Report::new("clipboard");
        r.pass("a", "b");
        r.write_atomic(&path).unwrap();
        r.skip("c", "d");
        r.write_atomic(&path).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["actions"].as_array().unwrap().len(), 2);
        assert!(!dir.join("r.json.tmp").exists());
        // Direktori tidak ada: galat, tanpa sisa.
        assert!(r
            .write_atomic(&dir.join("tidak-ada").join("r.json"))
            .is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finish_exit_codes() {
        let dir = scratch("finish");
        let path = dir.join("r.json");
        // Kosong -> fail "titik masuk tidak menghasilkan aksi".
        assert_eq!(finish(Report::new("input"), &path), 1);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["actions"][0]["status"], "fail");
        let mut ok = Report::new("input");
        ok.pass("a", "");
        ok.skip("b", "");
        assert_eq!(finish(ok, &path), 0);
        // Gagal menulis -> 3.
        let mut ok = Report::new("input");
        ok.pass("a", "");
        assert_eq!(finish(ok, &dir.join("tidak-ada").join("r.json")), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skeleton_modes_fail_with_not_implemented() {
        let dir = scratch("skeleton");
        for m in [Mode::Input, Mode::Capture, Mode::Clipboard] {
            let path = dir.join(format!("{}.json", m.as_str()));
            assert_eq!(run(m, &path), 1);
            let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(v["mode"], m.as_str());
            assert_eq!(v["actions"][0]["status"], "fail");
            assert_eq!(v["actions"][0]["detail"], "belum diimplementasikan");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
