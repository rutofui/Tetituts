//! Uji-diri clipboard TANPA mengubah `selftest/mod.rs` maupun biner `tetituts-selftest`
//! (titik masuk di bawah dipanggil `selftest::run`). Berjalan di thread utama.
//!
//! `run_clipboard` memakai pasteboard UMUM lewat `clipboard::System::new`. Membaca isi pasteboard
//! umum dapat memunculkan peringatan privasi macOS, jadi hanya dijalankan dari bundel
//! bertanda tangan. Isi pengguna disimpan penuh (semua item, semua tipe, data mentah)
//! dan DIPULIHKAN oleh penjaga `Guard` (`Drop`) walau aksi gagal atau panik.
//!
//! Isi pengguna tidak boleh hilang, jadi pada pasteboard umum uji-diri hanya lanjut bila
//! `accessBehavior == AlwaysAllow` (atau OS < 15.4 tanpa properti itu); `Default`/`Ask`/`AlwaysDeny`
//! -> `missing_permission("clipboard-access")` tanpa membaca isi. Bila isi tetap tak terbaca utuh
//! (ada tipe di pasteboard tetapi snapshot tanpa data, atau ada tipe item tanpa data), uji-diri
//! batal dengan `fail("clipboard-access")` SEBELUM menyentuh pasteboard.
//!
//! Aksi (nama stabil): `clipboard-access`, `clipboard-token-changes`, `clipboard-peek-text`,
//! `clipboard-peek-files`, `clipboard-peek-empty`, `clipboard-ours`, `clipboard-sensitive`,
//! `clipboard-stale-write`, `clipboard-read-text`, `clipboard-read-files`,
//! `clipboard-clear-if-token`, `clipboard-restore`.

use super::Report;
use crate::clipboard::{self, System, CONCEALED_TYPE};
use crate::AdapterOpts;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSPasteboard, NSPasteboardAccessBehavior as B, NSPasteboardItem};
use objc2_foundation::{NSData, NSString};
use tetituts::ports::{ClipContent, ClipWriteError, ClipboardBackend};
use tetituts::proto::ClipKind;

/// Isi mentah satu pasteboard: per item, daftar (tipe, data).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    name: Option<String>,
    items: Vec<Vec<(String, Vec<u8>)>>,
    /// Jumlah tipe item yang datanya tidak terbaca (`dataForType` nil).
    missing: usize,
}

impl Snapshot {
    /// Simpan seluruh isi pasteboard (`None` = umum). Membaca data mentah.
    pub fn take(name: Option<&str>) -> Snapshot {
        autoreleasepool(|_| {
            let pb = clipboard::pasteboard(name);
            let mut items = Vec::new();
            let mut missing = 0;
            for item in pb.pasteboardItems().map(|a| a.to_vec()).unwrap_or_default() {
                let mut entries = Vec::new();
                for t in item.types().iter() {
                    match item.dataForType(&t) {
                        Some(d) => entries.push((t.to_string(), d.to_vec())),
                        None => missing += 1,
                    }
                }
                items.push(entries);
            }
            Snapshot {
                name: name.map(str::to_string),
                items,
                missing,
            }
        })
    }

    /// Kosongkan lalu tulis ulang isi tersimpan.
    pub fn restore(&self) {
        autoreleasepool(|_| {
            let pb = clipboard::pasteboard(self.name.as_deref());
            pb.clearContents();
            let mut v = Vec::new();
            for entries in &self.items {
                let item = NSPasteboardItem::new();
                for (t, d) in entries {
                    let _ = item.setData_forType(&NSData::with_bytes(d), &NSString::from_str(t));
                }
                v.push(objc2::runtime::ProtocolObject::from_retained(item));
            }
            if !v.is_empty() {
                pb.writeObjects(&objc2_foundation::NSArray::from_retained_slice(&v));
            }
        });
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Isi tak terbaca utuh: pasteboard punya `pb_types` tipe tetapi snapshot tanpa data, atau ada
    /// tipe item tanpa data. Memulihkan snapshot seperti ini akan menghapus isi pengguna; murni.
    pub fn unreadable(&self, pb_types: usize) -> bool {
        self.missing > 0 || (pb_types > 0 && self.items.iter().all(|e| e.is_empty()))
    }
}

/// Boleh membaca/mengubah pasteboard ini? Umum (`general`): hanya `AlwaysAllow` atau OS tanpa
/// `accessBehavior` (`None`); bernama: semua kecuali `AlwaysDeny`. `Err` = alasan; murni.
pub fn gate(general: bool, behavior: Option<B>) -> Result<(), &'static str> {
    match behavior {
        Some(B::AlwaysDeny) => {
            Err("Pasteboard access was denied (System Settings > Privacy & Security > Pasteboard)")
        }
        None | Some(B::AlwaysAllow) => Ok(()),
        Some(_) if !general => Ok(()),
        Some(_) => Err(
            "Pasteboard access must be set to \"Allow\" (System Settings > Privacy & Security > Pasteboard). \
             Reading now could trigger a prompt and clear the clipboard contents",
        ),
    }
}

fn pb_type_count(name: Option<&str>) -> usize {
    autoreleasepool(|_| clipboard::pasteboard(name).types().map_or(0, |a| a.count()))
}

/// Memulihkan isi pasteboard saat di-drop.
pub struct Guard(Snapshot);

impl Guard {
    pub fn new(name: Option<&str>) -> Guard {
        Guard(Snapshot::take(name))
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.0
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.restore();
    }
}

/// Tulis langsung (tanpa `System`) satu item dengan pasangan (tipe, string); meniru pihak lain.
fn raw_write(name: Option<&str>, pairs: &[(&str, &str)]) {
    autoreleasepool(|_| {
        let pb: objc2::rc::Retained<NSPasteboard> = clipboard::pasteboard(name);
        pb.clearContents();
        let item = NSPasteboardItem::new();
        for (t, v) in pairs {
            let _ = item.setString_forType(&NSString::from_str(v), &NSString::from_str(t));
        }
        let arr = objc2_foundation::NSArray::from_retained_slice(&[
            objc2::runtime::ProtocolObject::from_retained(item),
        ]);
        pb.writeObjects(&arr);
    });
}

fn raw_clear(name: Option<&str>) {
    autoreleasepool(|_| {
        clipboard::pasteboard(name).clearContents();
    });
}

/// Mode `clipboard`: pasteboard umum, isi pengguna dipulihkan.
pub fn run_clipboard(report: &mut Report) {
    run_on(report, None);
}

/// Seluruh urutan aksi pada pasteboard `name` (`None` = umum); bernama dipakai tes.
pub fn run_on(report: &mut Report, name: Option<&str>) {
    let opts = AdapterOpts::new("selftest");
    let mut sys = match name {
        None => System::new(&opts),
        Some(n) => System::named(n, &opts),
    }
    .expect("System::new should succeed");

    let behavior = autoreleasepool(|_| clipboard::access_behavior(&clipboard::pasteboard(name)));
    if let Err(why) = gate(name.is_none(), behavior) {
        report.missing_permission("clipboard-access", why);
        return;
    }
    // Snapshot diperiksa SEBELUM dijadikan Guard: Guard memulihkan saat drop, dan memulihkan
    // snapshot yang tak utuh justru menghapus isi pengguna.
    let snap = Snapshot::take(name);
    if snap.unreadable(pb_type_count(name)) {
        report.fail(
            "clipboard-access",
            "Could not read all clipboard contents. The test stopped to preserve them",
        );
        return;
    }
    report.pass("clipboard-access", "Access granted and all contents read");

    let guard = Guard(snap);
    actions(report, &mut sys, name);
    // Pulihkan lalu verifikasi dengan membandingkan isi mentah.
    let before = guard.snapshot().clone();
    drop(guard);
    let after = Snapshot::take(name);
    if after == before {
        report.pass(
            "clipboard-restore",
            format!("Restored {} clipboard items", before.items.len()),
        );
    } else {
        report.fail(
            "clipboard-restore",
            "Clipboard contents differed after restoration",
        );
    }
}

fn check(report: &mut Report, name: &str, r: Result<String, String>) {
    match r {
        Ok(d) => report.pass(name, d),
        Err(d) => report.fail(name, d),
    }
}

fn actions(report: &mut Report, sys: &mut System, name: Option<&str>) {
    // Mulai dari keadaan kosong yang diketahui.
    raw_clear(name);

    check(report, "clipboard-token-changes", {
        let t0 = sys.change_token();
        match sys.write_text("tetituts-self-test", t0) {
            Ok(t1) if t1 != t0 && t1 == sys.change_token() => Ok(format!("{t0} -> {t1}")),
            other => Err(format!(
                "The token did not change or writing failed: {other:?}"
            )),
        }
    });

    check(report, "clipboard-peek-text", {
        match sys.peek() {
            Ok(m) if m.kind == Some(ClipKind::Text { bytes: 0 }) => Ok("Text detected".into()),
            other => Err(format!("{other:?}")),
        }
    });

    check(report, "clipboard-ours", {
        match sys.peek() {
            Ok(m) if m.ours && !m.sensitive => {
                Ok("Locally written content is marked as ours".into())
            }
            other => Err(format!("{other:?}")),
        }
    });

    let tmp = std::env::temp_dir().join(format!("tetituts-selftest-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp);
    let files: Vec<_> = ["a.txt", "b.txt"].iter().map(|n| tmp.join(n)).collect();
    for f in &files {
        let _ = std::fs::write(f, b"x");
    }
    let canon: Vec<_> = files
        .iter()
        .map(|f| std::fs::canonicalize(f).unwrap_or_else(|_| f.clone()))
        .collect();

    check(report, "clipboard-peek-files", {
        let t = sys.change_token();
        match sys
            .write_files(&canon, t)
            .and_then(|_| sys.peek().map_err(ClipWriteError::Io))
        {
            Ok(m) if matches!(m.kind, Some(ClipKind::Files { .. })) && m.ours => {
                Ok("Files detected".into())
            }
            other => Err(format!("{other:?}")),
        }
    });

    check(report, "clipboard-read-files", {
        match sys.read() {
            Ok(r) => match r.content {
                ClipContent::Files(got) => {
                    let got: Vec<_> = got
                        .iter()
                        .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()))
                        .collect();
                    if got == canon {
                        Ok(format!("{} files", got.len()))
                    } else {
                        Err(format!("Different paths received: {got:?}"))
                    }
                }
                other => Err(format!("Expected Files, received {other:?}")),
            },
            Err(e) => Err(e.to_string()),
        }
    });

    check(report, "clipboard-read-text", {
        let t = sys.change_token();
        match sys
            .write_text("hello \u{1F600} test", t)
            .and_then(|_| sys.read().map_err(ClipWriteError::Io))
        {
            Ok(r) if r.content == ClipContent::Text("hello \u{1F600} test".into()) && r.ours => {
                Ok("Read the complete text".into())
            }
            other => Err(format!("{other:?}")),
        }
    });

    check(report, "clipboard-stale-write", {
        let stale = sys.change_token();
        raw_write(name, &[("public.utf8-plain-text", "other-writer")]);
        let res = sys.write_text("overwrite", stale);
        let kept = sys.read().map(|r| r.content);
        match (res, kept) {
            (Err(ClipWriteError::Changed), Ok(ClipContent::Text(t))) if t == "other-writer" => {
                Ok("Changed. The other writer's clipboard contents were preserved".into())
            }
            other => Err(format!("{other:?}")),
        }
    });

    check(report, "clipboard-sensitive", {
        raw_write(
            name,
            &[("public.utf8-plain-text", "secret"), (CONCEALED_TYPE, "")],
        );
        match sys.peek() {
            Ok(m) if m.sensitive && !m.ours => Ok("ConcealedType detected".into()),
            other => Err(format!("{other:?}")),
        }
    });

    check(report, "clipboard-peek-empty", {
        raw_clear(name);
        match sys.peek() {
            Ok(m) if m.kind.is_none() && !m.sensitive && !m.ours => {
                Ok("An empty clipboard returned None".into())
            }
            other => Err(format!("{other:?}")),
        }
    });

    check(report, "clipboard-clear-if-token", {
        let t = sys.change_token();
        let w = sys.write_text("x", t);
        let cur = sys.change_token();
        let wrong = sys.clear_if_token(cur.wrapping_add(7));
        let right = sys.clear_if_token(cur);
        match (w, wrong, right, sys.peek()) {
            (Ok(_), Ok(false), Ok(true), Ok(m)) if m.kind.is_none() => {
                Ok("A mismatched token returned false. A matching token returned true and cleared the clipboard".into())
            }
            other => Err(format!("{other:?}")),
        }
    });

    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_general_needs_always_allow() {
        assert!(gate(true, Some(B::AlwaysAllow)).is_ok());
        assert!(gate(true, None).is_ok());
        for b in [B::Default, B::Ask, B::AlwaysDeny, B(99)] {
            assert!(gate(true, Some(b)).is_err(), "{b:?}");
        }
        // Pasteboard bernama tidak berprivasi: hanya AlwaysDeny yang menghentikan.
        assert!(gate(false, Some(B::Default)).is_ok());
        assert!(gate(false, Some(B::AlwaysDeny)).is_err());
    }

    #[test]
    fn unreadable_snapshot_is_detected() {
        let snap = |items: Vec<Vec<(String, Vec<u8>)>>, missing| Snapshot {
            name: None,
            items,
            missing,
        };
        let ok = vec![vec![("public.utf8-plain-text".to_string(), b"x".to_vec())]];
        assert!(!snap(vec![], 0).unreadable(0)); // kosong sungguhan
        assert!(!snap(ok.clone(), 0).unreadable(2)); // tipe implisit tambahan boleh
        assert!(snap(vec![], 0).unreadable(1)); // ada tipe, tak ada item terbaca
        assert!(snap(vec![vec![]], 0).unreadable(1)); // item tanpa data
        assert!(snap(ok, 1).unreadable(1)); // sebagian tipe tak terbaca
    }
}
