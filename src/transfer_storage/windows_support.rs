//! Windows error handling and path conversion, testable on any host.

use std::io;
use std::path::{Path, PathBuf};

const ERROR_FILE_EXISTS: i32 = 80;
const ERROR_ALREADY_EXISTS: i32 = 183;
const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_SHARING_VIOLATION: i32 = 32;

/// Jeda (ms) antar percobaan ulang pindah satu entri: total 1550 ms, 5 percobaan ulang.
const MOVE_RETRY_DELAYS_MS: [u64; 5] = [50, 100, 200, 400, 800];

/// Anggaran total jeda coba ulang per panggilan `publish`, untuk SEMUA entri bersama:
/// banyak entri yang terkunci tidak menahan utas `xfer-publish` N × 1,55 s.
pub(super) const MOVE_RETRY_BUDGET_MS: u64 = 2000;

/// Jeda sebelum percobaan ulang ke-`attempt` (0-based), dipotong ke sisa `budget` lalu
/// dikurangkan darinya; `None` = berhenti (jadwal atau anggaran habis).
fn take_retry_delay(attempt: usize, budget: &mut u64) -> Option<u64> {
    let ms = (*MOVE_RETRY_DELAYS_MS.get(attempt)?).min(*budget);
    if ms == 0 {
        return None;
    }
    *budget -= ms;
    Some(ms)
}

/// Galat pindah yang lazim sesaat (pemindai AV/pengindeks memegang berkas):
/// dicoba ulang, dan bila menetap data TETAP di staging (tidak dihapus).
fn is_transient_code(code: i32) -> bool {
    matches!(code, ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
}

/// Kode galat Win32 "nama tujuan sudah ada" untuk `MoveFileExW` tanpa menimpa.
fn is_exists_code(code: i32) -> bool {
    matches!(code, ERROR_FILE_EXISTS | ERROR_ALREADY_EXISTS)
}

/// Galat pindah yang membiarkan entri tetap di staging (`Conflict`, dapat dicoba lagi);
/// kode lain berarti entri dihapus (`Failed`).
pub(super) fn keeps_staged_code(code: i32) -> bool {
    is_exists_code(code) || is_transient_code(code)
}

/// Jalur manifest ('/') menjadi jalur relatif per komponen di bawah `base`.
pub(super) fn join_manifest(base: &Path, path: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    out.extend(path.split('/'));
    out
}

/// Jalur UTF-16 siap `MoveFileExW`: jalur panjang (>= 240 unit) diberi awalan
/// `\\?\` (UNC: `\\?\UNC\`) agar tidak terkena batas MAX_PATH. Jalur yang sudah
/// berawalan `\\?\` atau `\\.\` dan jalur pendek tidak diubah. Hasil berakhir NUL.
pub(super) fn wide_path(path: &[u16]) -> Vec<u16> {
    let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let bs = u16::from(b'\\');
    let mut out = if path.len() < 240
        || path.starts_with(&units(r"\\?\"))
        || path.starts_with(&units(r"\\.\"))
    {
        path.to_vec()
    } else if path.starts_with(&[bs, bs]) {
        let mut v = units(r"\\?\UNC\");
        v.extend_from_slice(&path[2..]);
        v
    } else {
        let mut v = units(r"\\?\");
        v.extend_from_slice(path);
        v
    };
    out.push(0);
    out
}

/// Retry only transient failures, charging each delay to the caller’s remaining budget.
pub(super) fn retry_transient(
    budget: &mut u64,
    mut operation: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let mut attempt = 0;
    loop {
        match operation() {
            Err(error) if error.raw_os_error().is_some_and(is_transient_code) => {
                match take_retry_delay(attempt, budget) {
                    Some(ms) => std::thread::sleep(std::time::Duration::from_millis(ms)),
                    None => return Err(error),
                }
                attempt += 1;
            }
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer_storage::validate_publish_name;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn transient_move_codes_are_retried_and_never_mean_delete() {
        // ACCESS_DENIED / SHARING_VIOLATION: sesaat (dicoba ulang, lalu tetap di staging).
        assert!(is_transient_code(5) && is_transient_code(32));
        // Kode "ada" ditangani sebagai Conflict, bukan galat sesaat; sisanya fatal.
        assert!(!is_transient_code(80) && !is_transient_code(183));
        assert!(!is_transient_code(2) && !is_transient_code(3) && !is_transient_code(112));
        // Keputusan publish: ada/sesaat → tetap di staging; galat lain → hapus.
        for code in [5, 32, 80, 183] {
            assert!(keeps_staged_code(code), "{code}");
        }
        for code in [2, 3, 112, 1] {
            assert!(!keeps_staged_code(code), "{code}");
        }
    }

    #[test]
    fn move_retry_is_bounded_to_about_two_seconds() {
        assert_eq!(MOVE_RETRY_DELAYS_MS.len(), 5);
        let total: u64 = MOVE_RETRY_DELAYS_MS.iter().sum();
        assert!((1000..=2000).contains(&total), "{total}");
        assert!(MOVE_RETRY_DELAYS_MS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn retry_budget_is_shared_by_all_entries_of_one_publish() {
        let mut budget = MOVE_RETRY_BUDGET_MS;
        // entri pertama yang terkunci: jadwal penuh (1550 ms)
        let first: Vec<u64> = (0..)
            .map_while(|a| take_retry_delay(a, &mut budget))
            .collect();
        assert_eq!(first, MOVE_RETRY_DELAYS_MS);
        // entri kedua: hanya sisa anggaran (450 ms), jeda terakhir dipotong
        let second: Vec<u64> = (0..)
            .map_while(|a| take_retry_delay(a, &mut budget))
            .collect();
        assert_eq!(second, [50, 100, 200, 100]);
        // entri berikutnya: tanpa jeda sama sekali; total tidak pernah melewati anggaran
        assert_eq!(take_retry_delay(0, &mut budget), None);
        assert_eq!(budget, 0);
    }

    #[test]
    fn retry_stops_on_success_or_when_the_budget_runs_out() {
        let mut attempts = 0;
        let mut budget = 1;
        retry_transient(&mut budget, || {
            attempts += 1;
            if attempts == 1 {
                return Err(io::Error::from_raw_os_error(ERROR_SHARING_VIOLATION));
            }
            Ok(())
        })
        .unwrap();
        assert_eq!((attempts, budget), (2, 0));

        let err = retry_transient(&mut budget, || {
            attempts += 1;
            Err(io::Error::from_raw_os_error(ERROR_ACCESS_DENIED))
        })
        .unwrap_err();
        assert_eq!(attempts, 3);
        assert_eq!(err.raw_os_error(), Some(ERROR_ACCESS_DENIED));
    }

    #[test]
    fn permanent_failures_do_not_spend_the_retry_budget() {
        let mut budget = MOVE_RETRY_BUDGET_MS;
        let err = retry_transient(&mut budget, || {
            Err(io::Error::from_raw_os_error(ERROR_ALREADY_EXISTS))
        })
        .unwrap_err();
        assert_eq!(err.raw_os_error(), Some(ERROR_ALREADY_EXISTS));
        assert_eq!(budget, MOVE_RETRY_BUDGET_MS);
    }

    #[test]
    fn exists_codes() {
        assert!(is_exists_code(80) && is_exists_code(183));
        assert!(!is_exists_code(5) && !is_exists_code(2));
    }

    #[test]
    fn manifest_path_joins_per_component() {
        let joined = join_manifest(Path::new("base"), "a/b/c.txt");
        assert_eq!(joined, Path::new("base").join("a").join("b").join("c.txt"));
    }

    #[test]
    fn wide_path_short_is_only_nul_terminated() {
        let mut want = u(r"C:\short");
        want.push(0);
        assert_eq!(wide_path(&u(r"C:\short")), want);
    }

    #[test]
    fn wide_path_long_gets_verbatim_prefix() {
        let long = format!(r"C:\{}", "a".repeat(300));
        assert_eq!(
            wide_path(&u(&long)),
            [u(r"\\?\"), u(&long), vec![0]].concat()
        );
        let unc = format!(r"\\srv\share\{}", "a".repeat(300));
        let want = [u(r"\\?\UNC\"), u(&unc[2..]), vec![0]].concat();
        assert_eq!(wide_path(&u(&unc)), want);
        let verbatim = format!(r"\\?\C:\{}", "a".repeat(300));
        assert_eq!(wide_path(&u(&verbatim)), [u(&verbatim), vec![0]].concat());
    }

    #[test]
    fn windows_names_rejected_by_publication_name_rule() {
        for bad in [
            "CON", "nul", "Com1", "LPT9.txt", "aux.", "name ", "name.", "a:b", "a\\b", "a<b",
            "a>b", "a\"b", "a|b", "a?b", "a*b", "CONIN$",
        ] {
            assert!(validate_publish_name(bad).is_err(), "{bad}");
        }
        assert!(validate_publish_name("Report 2026.txt").is_ok());
    }
}
