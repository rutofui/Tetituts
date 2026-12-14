//! Matriks dukungan, bukti pengujian, dan status IPC untuk fitur yang dibangun.

use tetituts::engine::api::SupportCell;
#[cfg(test)]
use tetituts::proto::Os;

/// Matriks dukungan yang disematkan ke biner. Diteruskan ke
/// `EngineConfig.support` lewat [`support_matrix`] (`runtime.rs`).
const SUPPORT_MATRIX_JSON: &str = include_str!("../support-matrix.json");

/// Nilai `os` yang sah di `support-matrix.json`:
/// `macos`, `windows`, `linux` = nama serde `proto::Os` apa adanya (Linux = sesi X11,
/// backend Linux v1), ditambah `linux_wayland` untuk sesi Wayland (eksperimental).
const MATRIX_OS: [&str; 4] = ["macos", "windows", "linux", "linux_wayland"];

/// Fitur di `support-matrix.json`; `drag_native` = drag lintas layar native
/// (bendera `experimental.drag_native`), `drop_zone` = zona drop di panel.
const MATRIX_FEATURES: [(&str, &str); 8] = [
    ("controller", "capture"),
    ("target", "inject"),
    ("both", "clipboard_text"),
    ("both", "clipboard_files"),
    ("both", "file_transfer"),
    ("controller", "broadcast"),
    ("both", "drag_native"),
    ("both", "drop_zone"),
];

/// Rute di `support-matrix.json`.
const MATRIX_ROUTES: [&str; 3] = ["lan", "tailscale", "ble"];

/// Kunci `os` matriks untuk sebuah perangkat: `Os` apa adanya,
/// kecuali `Os::Linux` dengan sesi Wayland → `linux_wayland`. Untuk peer yang sesinya
/// tidak diketahui, panggil dengan `wayland_session = false` (sel `linux`).
#[cfg(test)]
fn matrix_os(os: Os, wayland_session: bool) -> &'static str {
    match os {
        Os::Macos => "macos",
        Os::Windows => "windows",
        Os::Linux if wayland_session => "linux_wayland",
        Os::Linux => "linux",
    }
}

/// Supported `code_status` values in `support-matrix.json` (decision M-6).
const CODE_STATUSES: [&str; 5] = [
    "verified-locally",
    "app-compiled",
    "adapter-compiled",
    "not-compiled",
    "not-implemented",
];

/// One evidence row in `support-matrix.json`. `code_status` records the implementation level.
/// `gate_status` records physical validation as `pending-validation` or `validation-passed <functional>+<route> <YYYY-MM-DD>`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MatrixEntry {
    pub os: String,
    pub role: String,
    pub feature: String,
    pub route: String,
    pub code_status: String,
    pub gate_status: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

impl MatrixEntry {
    fn key(&self) -> String {
        format!("{}/{}/{}/{}", self.os, self.role, self.feature, self.route)
    }

    fn required_gates(&self) -> Option<(&str, &str)> {
        let functional = match (self.os.as_str(), self.feature.as_str()) {
            ("linux_wayland", "drag_native") => return None,
            (_, "drag_native") => "GF-DRAG",
            ("macos", _) => "GF-MAC2",
            ("windows", _) => "GF-WIN",
            ("linux", _) => "GF-X11",
            ("linux_wayland", _) => "GF-WL",
            _ => return None,
        };
        let route = match self.route.as_str() {
            "lan" => "GF-LAN",
            "tailscale" => "GF-TS",
            "ble" => "GF-BLE",
            _ => return None,
        };
        Some((functional, route))
    }

    fn valid_gate(&self) -> bool {
        let pending = self.gate_status == "pending-validation";
        if self.evidence.is_empty() {
            return pending;
        }
        let Some((functional, route)) = self.required_gates() else {
            return false;
        };
        let Some(sha) = self.evidence[0].split('/').nth(2) else {
            return false;
        };
        if sha.len() != 40
            || !sha
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return false;
        }
        let sheets = [functional, route].map(|gate| format!("gerbang/hasil/{sha}/{gate}.md"));
        if self.evidence.len() > 2
            || (self.evidence.len() == 2 && self.evidence[0] == self.evidence[1])
            || !self.evidence.iter().all(|path| sheets.contains(path))
        {
            return false;
        }
        pending
            || (self.code_status != "not-implemented"
                && self
                    .gate_status
                    .strip_prefix(&format!("validation-passed {functional}+{route} "))
                    .is_some_and(valid_gate_date)
                && self.evidence.len() == 2
                && sheets.iter().all(|sheet| self.evidence.contains(sheet)))
    }

    /// Expose one support status per row. Unimplemented features take precedence over
    /// validation metadata. A recorded validation result takes precedence over build status.
    fn ipc_status(&self) -> &str {
        match self.code_status.as_str() {
            "not-implemented" => "not-implemented",
            _ if self.gate_status.starts_with("validation-passed ") => "passed",
            s @ ("adapter-compiled" | "not-compiled") => s,
            _ => "pending-validation",
        }
    }
}

fn valid_gate_date(date: &str) -> bool {
    let bytes = date.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes
            .iter()
            .enumerate()
            .all(|(i, b)| matches!(i, 4 | 7) || b.is_ascii_digit())
    {
        return false;
    }
    let year: u32 = date[..4].parse().unwrap();
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match &date[5..7] {
        "04" | "06" | "09" | "11" => 30,
        "02" => {
            if leap {
                29
            } else {
                28
            }
        }
        "01" | "03" | "05" | "07" | "08" | "10" | "12" => 31,
        _ => return false,
    };
    year > 0 && (1..=days).contains(&date[8..].parse::<u32>().unwrap())
}

/// `SupportCell.status` for a feature excluded from this build.
const STATUS_NOT_IN_BUILD: &str = "not-in-build";

/// Mengurai [`SUPPORT_MATRIX_JSON`] ke entri dua bidang.
fn support_entries() -> Result<Vec<MatrixEntry>, serde_json::Error> {
    parse_entries(SUPPORT_MATRIX_JSON)
}

fn parse_entries(json: &str) -> Result<Vec<MatrixEntry>, serde_json::Error> {
    use serde::de::Error;
    let entries: Vec<MatrixEntry> = serde_json::from_str(json)?;
    let mut keys = std::collections::HashSet::with_capacity(entries.len());
    for entry in &entries {
        if !MATRIX_OS.contains(&entry.os.as_str())
            || !MATRIX_FEATURES.contains(&(entry.role.as_str(), entry.feature.as_str()))
            || !MATRIX_ROUTES.contains(&entry.route.as_str())
            || !CODE_STATUSES.contains(&entry.code_status.as_str())
            || !entry.valid_gate()
            || !keys.insert((&entry.os, &entry.role, &entry.feature, &entry.route))
        {
            return Err(serde_json::Error::custom(format!(
                "invalid or duplicate support row: {}",
                entry.key()
            )));
        }
    }
    if keys.len() != MATRIX_OS.len() * MATRIX_FEATURES.len() * MATRIX_ROUTES.len() {
        return Err(serde_json::Error::custom("incomplete support matrix"));
    }
    Ok(entries)
}

/// Ubah matriks yang telah divalidasi ke bentuk IPC dengan satu status per sel.
pub(crate) fn support_matrix() -> Result<Vec<SupportCell>, serde_json::Error> {
    Ok(support_cells(support_entries()?))
}

fn support_cells(entries: Vec<MatrixEntry>) -> Vec<SupportCell> {
    entries
        .into_iter()
        .map(|e| {
            // Only input and clipboard require Wayland adapters. Ordinary
            // transfers and the drop zone still work in reduced Linux builds.
            let omitted = (e.route == "ble" && !cfg!(feature = "ble"))
                || (e.os == "linux_wayland"
                    && matches!(
                        e.feature.as_str(),
                        "capture" | "inject" | "broadcast" | "clipboard_text" | "clipboard_files"
                    )
                    && cfg!(all(target_os = "linux", not(feature = "wayland"))));
            let status = if omitted {
                STATUS_NOT_IN_BUILD.to_owned()
            } else {
                e.ipc_status().to_owned()
            };
            SupportCell {
                os: e.os,
                role: e.role,
                feature: e.feature,
                route: e.route,
                status,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn sheet_links_match(markdown: &str, expected: &[String]) -> bool {
        let mut links: Vec<_> = markdown
            .split("](")
            .skip(1)
            .filter_map(|link| link.split_once(')').map(|(target, _)| target))
            .filter(|target| target.contains("hasil/"))
            .collect();
        let mut expected: Vec<_> = expected.iter().map(String::as_str).collect();
        links.sort_unstable();
        expected.sort_unstable();
        links == expected
    }

    #[test]
    fn sheet_link_parity_rejects_missing_extra_and_duplicate() {
        let path = "gerbang/hasil/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/GF-MAC2.md";
        let link = format!("[sheet]({path})");
        let expected = vec![path.to_owned()];
        assert!(sheet_links_match(&link, &expected));
        assert!(!sheet_links_match("", &expected));
        assert!(!sheet_links_match(&link, &[]));
        assert!(!sheet_links_match(&format!("{link} {link}"), &expected));
    }

    #[test]
    fn table_a_matches_embedded_matrix() {
        let entries = support_entries().unwrap();
        let doc = include_str!("../../docs/matriks-kemampuan.md");
        let table = doc
            .split_once("## Table A.")
            .unwrap()
            .1
            .split_once("## Table B.")
            .unwrap()
            .0;
        let mut expected: std::collections::HashMap<_, _> =
            entries.iter().map(|e| (e.key(), e)).collect();
        for row in table.lines().filter(|line| line.starts_with("| `")) {
            let cols: Vec<_> = row
                .trim_matches('|')
                .split('|')
                .map(|c| c.trim().trim_matches('`'))
                .collect();
            assert_eq!(cols.len(), 5, "{row}");
            let entry = expected
                .remove(cols[0])
                .expect("unknown or duplicate Table A key");
            assert_eq!(cols[1], entry.code_status, "{row}");
            assert_eq!(cols[2], entry.gate_status, "{row}");
            if let Some((functional, route)) = entry.required_gates() {
                assert_eq!(cols[4], format!("{functional} + {route}"), "{row}");
            }
            assert!(sheet_links_match(cols[3], &entry.evidence), "{row}");
            for path in &entry.evidence {
                assert!(
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../docs")
                        .join(path)
                        .is_file(),
                    "{path}"
                );
            }
        }
        assert!(
            expected.is_empty(),
            "missing Table A rows: {:?}",
            expected.keys()
        );
    }

    #[test]
    fn first_physical_pass_changes_only_its_ipc_cell() {
        let mut rows: serde_json::Value = serde_json::from_str(SUPPORT_MATRIX_JSON).unwrap();
        let before = support_cells(parse_entries(&rows.to_string()).unwrap());
        let status = "validation-passed GF-MAC2+GF-LAN 2028-02-29";
        rows[0]["gate_status"] = status.into();
        rows[0]["evidence"] = serde_json::json!([
            "gerbang/hasil/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/GF-MAC2.md",
            "gerbang/hasil/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/GF-LAN.md"
        ]);
        let after = support_cells(parse_entries(&rows.to_string()).unwrap());
        assert_eq!(after[0].status, "passed");
        assert_eq!(before[1..], after[1..]);
        for (field, value) in [
            ("gate_status", "validation-passed GF-LAN 2028-02-29"),
            ("gate_status", "validation-passed GF-WIN+GF-LAN 2028-02-29"),
            ("gate_status", "validation-passed GF-MAC2+GF-LAN 2027-02-29"),
            ("gate_status", "passed"),
            ("code_status", "not-implemented"),
            ("code_status", "unknown"),
        ] {
            let mut invalid = rows.clone();
            invalid[0][field] = value.into();
            assert!(parse_entries(&invalid.to_string()).is_err(), "{value}");
        }
        rows[0]["evidence"][1] = "gerbang/GF-LAN.md".into();
        assert!(parse_entries(&rows.to_string()).is_err());
        rows[0] = rows[1].clone();
        assert!(parse_entries(&rows.to_string()).is_err());
    }

    #[test]
    fn radio_and_wayland_build_requirements_are_independent() {
        let cells = support_matrix().unwrap();
        assert!(cells.iter().any(|c| c.route == "ble"));
        for c in cells {
            assert_eq!(
                c.status == STATUS_NOT_IN_BUILD,
                (c.route == "ble" && !cfg!(feature = "ble"))
                    || (c.os == "linux_wayland"
                        && !matches!(
                            c.feature.as_str(),
                            "file_transfer" | "drop_zone" | "drag_native"
                        )
                        && cfg!(all(target_os = "linux", not(feature = "wayland")))),
                "{c:?}"
            );
        }
    }

    #[test]
    fn ipc_status_keeps_not_built_and_gate_wins() {
        let e = |code: &str, gate: &str| MatrixEntry {
            os: "windows".into(),
            role: "controller".into(),
            feature: "capture".into(),
            route: "lan".into(),
            code_status: code.into(),
            gate_status: gate.into(),
            evidence: Vec::new(),
        };
        let wait = "pending-validation";
        assert_eq!(e("adapter-compiled", wait).ipc_status(), "adapter-compiled");
        assert_eq!(e("not-compiled", wait).ipc_status(), "not-compiled");
        assert_eq!(e("app-compiled", wait).ipc_status(), wait);
        assert_eq!(e("verified-locally", wait).ipc_status(), wait);
        assert_eq!(e("not-implemented", wait).ipc_status(), "not-implemented");
        let passed = "validation-passed GF-WIN+GF-LAN 2026-12-01";
        assert_eq!(e("adapter-compiled", passed).ipc_status(), "passed");
    }

    #[test]
    fn matrix_os_maps_frozen_os_type() {
        for (os, name) in [
            (Os::Macos, "macos"),
            (Os::Windows, "windows"),
            (Os::Linux, "linux"),
        ] {
            // Nama serde Os = kunci matriks, sehingga `me.os`/`peer.os` langsung cocok.
            assert_eq!(serde_json::to_value(os).unwrap(), serde_json::json!(name));
            assert_eq!(matrix_os(os, false), name);
        }
        assert_eq!(matrix_os(Os::Linux, true), "linux_wayland");
        assert_eq!(matrix_os(Os::Macos, true), "macos");
        assert_eq!(matrix_os(Os::Windows, true), "windows");
    }

    #[test]
    fn frozen_app_state_fixture_uses_matrix_os_values() {
        let raw: serde_json::Value =
            serde_json::from_str(include_str!("../../fixtures/ipc/app_state.json")).unwrap();
        let support = raw["support"].as_array().expect("support");
        assert!(!support.is_empty());
        for cell in support {
            let os = cell["os"].as_str().unwrap();
            assert!(MATRIX_OS.contains(&os), "fixture os {os}");
        }
    }
}
