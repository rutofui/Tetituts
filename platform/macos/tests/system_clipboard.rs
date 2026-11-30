//! Tes clipboard macOS (WS-21). HANYA pasteboard bernama unik; pasteboard umum tidak disentuh.
#![cfg(target_os = "macos")]

mod system_clipboard {
    use objc2::msg_send;
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSPasteboard, NSPasteboardItem};
    use objc2_foundation::{NSArray, NSData, NSString};
    use platform_macos::clipboard::{
        System, AUTO_GENERATED_TYPE, CONCEALED_TYPE, ORIGIN_TYPE, TRANSIENT_TYPE,
    };
    use platform_macos::AdapterOpts;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tetituts::ports::{ClipCaps, ClipContent, ClipWriteError, ClipboardBackend};
    use tetituts::proto::ClipKind;

    static N: AtomicU32 = AtomicU32::new(0);

    /// Pasteboard bernama unik; dilepas global saat di-drop.
    struct Board {
        name: String,
    }

    impl Board {
        fn new() -> Board {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            Board {
                name: format!(
                    "local.tetituts.test.{}.{}.{nanos}",
                    std::process::id(),
                    N.fetch_add(1, Ordering::SeqCst)
                ),
            }
        }

        fn sys(&self, profile: &str) -> System {
            System::named(&self.name, &AdapterOpts::new(profile)).unwrap()
        }

        fn pb(&self) -> Retained<NSPasteboard> {
            NSPasteboard::pasteboardWithName(&NSString::from_str(&self.name))
        }

        /// Tulis "pihak lain": satu item dengan pasangan (tipe, string).
        fn raw(&self, pairs: &[(&str, &str)]) {
            self.raw_items(&[pairs]);
        }

        fn raw_items(&self, items: &[&[(&str, &str)]]) {
            autoreleasepool(|_| {
                let pb = self.pb();
                pb.clearContents();
                let v: Vec<_> = items
                    .iter()
                    .map(|pairs| {
                        let item = NSPasteboardItem::new();
                        for (t, val) in pairs.iter() {
                            if *t == "public.png" || *t == "public.rtf" {
                                item.setData_forType(
                                    &NSData::with_bytes(val.as_bytes()),
                                    &NSString::from_str(t),
                                );
                            } else {
                                item.setString_forType(
                                    &NSString::from_str(val),
                                    &NSString::from_str(t),
                                );
                            }
                        }
                        ProtocolObject::from_retained(item)
                    })
                    .collect();
                assert!(pb.writeObjects(&NSArray::from_retained_slice(&v)));
            });
        }

        fn clear(&self) {
            autoreleasepool(|_| {
                self.pb().clearContents();
            });
        }
    }

    impl Drop for Board {
        fn drop(&mut self) {
            autoreleasepool(|_| {
                let pb = self.pb();
                // SAFETY: `releaseGlobally` adalah metode void NSPasteboard tanpa argumen
                // (belum ada di binding objc2-app-kit).
                let () = unsafe { msg_send![&*pb, releaseGlobally] };
            });
        }
    }

    const TEXT: &str = "public.utf8-plain-text";

    fn tmp_files(tag: &str, names: &[&str]) -> (PathBuf, Vec<PathBuf>) {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("tetituts-ws21-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let v = names
            .iter()
            .map(|n| {
                let p = dir.join(n);
                std::fs::write(&p, n.as_bytes()).unwrap();
                p
            })
            .collect();
        (dir, v)
    }

    #[test]
    fn system_is_send_and_caps() {
        fn is_send<T: Send>() {}
        is_send::<System>();
        let b = Board::new();
        assert_eq!(
            b.sys("p").caps(),
            ClipCaps {
                text: true,
                files: true
            }
        );
    }

    #[test]
    fn system_token_changes_after_write() {
        let b = Board::new();
        let mut s = b.sys("p");
        let t0 = s.change_token();
        let t1 = s.write_text("halo", t0).unwrap();
        assert_ne!(t0, t1);
        assert_eq!(t1, s.change_token());
        // Tulisan kedua dengan token baru berhasil; token lama gagal.
        let t2 = s.write_text("dua", t1).unwrap();
        assert_ne!(t1, t2);
        assert!(matches!(
            s.write_text("tiga", t1),
            Err(ClipWriteError::Changed)
        ));
    }

    #[test]
    fn system_write_with_stale_token_does_not_overwrite_other_party() {
        let b = Board::new();
        let mut s = b.sys("p");
        let stale = s.change_token();
        b.raw(&[(TEXT, "pihak-lain")]);
        assert!(matches!(
            s.write_text("timpa", stale),
            Err(ClipWriteError::Changed)
        ));
        let r = s.read().unwrap();
        assert_eq!(r.content, ClipContent::Text("pihak-lain".into()));
        assert!(!r.ours);
        let (dir, files) = tmp_files("stale", &["a.txt"]);
        assert!(matches!(
            s.write_files(&files, stale),
            Err(ClipWriteError::Changed)
        ));
        assert_eq!(
            s.read().unwrap().content,
            ClipContent::Text("pihak-lain".into())
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn system_own_write_is_marked_ours_text_and_files() {
        let b = Board::new();
        let mut s = b.sys("p");
        s.write_text("x", s.change_token()).unwrap();
        let m = s.peek().unwrap();
        assert!(m.ours && !m.sensitive);
        assert_eq!(m.kind, Some(ClipKind::Text { bytes: 0 }));
        assert_eq!(m.token, s.change_token());

        let (dir, files) = tmp_files("ours", &["a.txt"]);
        s.write_files(&files, s.change_token()).unwrap();
        let m = s.peek().unwrap();
        assert!(m.ours);
        assert!(matches!(m.kind, Some(ClipKind::Files { .. })));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn system_ours_ignores_profile_and_records_it() {
        let b = Board::new();
        let mut other = b.sys("profil-lain");
        other.write_text("x", other.change_token()).unwrap();
        // Profil berbeda di pasteboard yang sama tetap `ours`.
        assert!(b.sys("saya").peek().unwrap().ours);
        // Nilai penanda = nama profil; kosong -> "default".
        let val = |bd: &Board| {
            autoreleasepool(|_| {
                bd.pb()
                    .stringForType(&NSString::from_str(ORIGIN_TYPE))
                    .map(|s| s.to_string())
            })
        };
        assert_eq!(val(&b).as_deref(), Some("profil-lain"));
        let mut d = b.sys("");
        d.write_text("y", d.change_token()).unwrap();
        assert_eq!(val(&b).as_deref(), Some("default"));
    }

    #[test]
    fn system_text_and_files_together_prefers_files() {
        let b = Board::new();
        let s = b.sys("p");
        let (dir, files) = tmp_files("finder", &["f.txt"]);
        let url = format!("file://{}", files[0].display());
        b.raw(&[(TEXT, "f.txt"), ("public.file-url", &url)]);
        let m = s.peek().unwrap();
        assert!(matches!(m.kind, Some(ClipKind::Files { .. })));
        assert!(!m.ours);
        let r = s.read().unwrap();
        assert_eq!(r.content, ClipContent::Files(files));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn system_multi_file_roundtrip() {
        let b = Board::new();
        let mut s = b.sys("p");
        let (dir, files) = tmp_files("multi", &["a b.txt", "c.txt", "d é.txt"]);
        s.write_files(&files, s.change_token()).unwrap();
        let m = s.peek().unwrap();
        assert!(matches!(m.kind, Some(ClipKind::Files { .. })));
        assert!(m.ours);
        let r = s.read().unwrap();
        // NSURL mengembalikan nama dalam bentuk NFD ("e\u{301}"); APFS tidak peka normalisasi, jadi
        // yang dibandingkan identitas berkasnya (dev, ino), bukan string path.
        let ClipContent::Files(got) = r.content else {
            panic!("harus Files: {:?}", r.content)
        };
        let id = |p: &PathBuf| {
            use std::os::unix::fs::MetadataExt;
            let m = std::fs::metadata(p).unwrap();
            (m.dev(), m.ino())
        };
        assert_eq!(
            got.iter().map(id).collect::<Vec<_>>(),
            files.iter().map(id).collect::<Vec<_>>()
        );
        assert!(r.ours);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn system_multi_item_types_are_union() {
        // `types` menggabungkan semua item: berkas di item ke-2 tetap terdeteksi.
        let b = Board::new();
        let s = b.sys("p");
        let (dir, files) = tmp_files("union", &["a.txt"]);
        let url = format!("file://{}", files[0].display());
        b.raw_items(&[&[(TEXT, "t")], &[("public.file-url", &url)]]);
        assert!(matches!(
            s.peek().unwrap().kind,
            Some(ClipKind::Files { .. })
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn system_write_files_rejects_relative_and_empty() {
        let b = Board::new();
        let mut s = b.sys("p");
        let t = s.change_token();
        for bad in [vec![PathBuf::from("relatif.txt")], vec![]] {
            match s.write_files(&bad, t) {
                Err(ClipWriteError::Io(e)) => {
                    assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput)
                }
                other => panic!("harus InvalidInput: {other:?}"),
            }
        }
        // Pasteboard tidak tersentuh.
        assert_eq!(s.change_token(), t);
    }

    #[test]
    fn system_image_only_and_empty_are_none_rtf_is_text() {
        let b = Board::new();
        let s = b.sys("p");
        assert_eq!(s.peek().unwrap().kind, None);
        b.raw(&[("public.png", "bukan-png-sungguhan")]);
        let m = s.peek().unwrap();
        assert_eq!(m.kind, None);
        assert!(!m.ours && !m.sensitive);
        // RTF-saja: AppKit menawarkan konversi implisit ke `public.utf8-plain-text` di `types`,
        // jadi dilaporkan sebagai teks (isi teks polos dari RTF).
        b.raw(&[("public.rtf", "{\\rtf1 halo dunia}")]);
        assert_eq!(s.peek().unwrap().kind, Some(ClipKind::Text { bytes: 0 }));
        assert_eq!(
            s.read().unwrap().content,
            ClipContent::Text("halo dunia".into())
        );
        b.clear();
        let m = s.peek().unwrap();
        assert_eq!(m.kind, None);
        let r = s.read().unwrap();
        assert_eq!(r.content, ClipContent::Empty);
        // Token tetap berubah pada tiap perubahan walau jenisnya tak didukung.
        let t = s.change_token();
        b.raw(&[("public.png", "x")]);
        assert_ne!(s.change_token(), t);
    }

    #[test]
    fn system_sensitive_markers() {
        let b = Board::new();
        let s = b.sys("p");
        for t in [CONCEALED_TYPE, TRANSIENT_TYPE, AUTO_GENERATED_TYPE] {
            b.raw(&[(TEXT, "rahasia"), (t, "")]);
            let m = s.peek().unwrap();
            assert!(m.sensitive, "{t}");
            assert!(!m.ours);
            assert_eq!(m.kind, Some(ClipKind::Text { bytes: 0 }));
            assert!(s.read().unwrap().sensitive, "{t}");
        }
        b.raw(&[(TEXT, "biasa")]);
        assert!(!s.peek().unwrap().sensitive);
    }

    #[test]
    fn system_read_text_roundtrip() {
        let b = Board::new();
        let mut s = b.sys("p");
        let txt = "halo \u{1F600} dunia\nbaris dua";
        let t = s.write_text(txt, s.change_token()).unwrap();
        let r = s.read().unwrap();
        assert_eq!(r.content, ClipContent::Text(txt.into()));
        assert_eq!(r.token, t);
        assert!(r.ours && !r.sensitive);
        // Teks pihak lain tidak ours.
        b.raw(&[(TEXT, "lain")]);
        let r = s.read().unwrap();
        assert_eq!(r.content, ClipContent::Text("lain".into()));
        assert!(!r.ours);
    }

    #[test]
    fn system_clear_if_token() {
        let b = Board::new();
        let mut s = b.sys("p");
        let t = s.write_text("x", s.change_token()).unwrap();
        assert!(!s.clear_if_token(t.wrapping_add(1)).unwrap());
        assert_eq!(s.peek().unwrap().kind, Some(ClipKind::Text { bytes: 0 }));
        assert!(s.clear_if_token(t).unwrap());
        assert_eq!(s.peek().unwrap().kind, None);
        assert_eq!(s.read().unwrap().content, ClipContent::Empty);
    }

    #[test]
    fn system_clear_if_token_keeps_unmarked_content() {
        // Token cocok tetapi isi bukan bertanda Tetituts (mis. pihak lain menyalin di jendela antara
        // clearContents dan pencatatan token): tidak boleh dihapus.
        let b = Board::new();
        let mut s = b.sys("p");
        b.raw(&[(TEXT, "milik pengguna")]);
        let t = s.change_token();
        assert!(!s.clear_if_token(t).unwrap());
        assert_eq!(
            s.read().unwrap().content,
            ClipContent::Text("milik pengguna".into())
        );
        assert_eq!(s.change_token(), t);
    }

    #[test]
    fn system_two_boards_are_independent() {
        let a = Board::new();
        let c = Board::new();
        let mut sa = a.sys("p");
        let sc = c.sys("p");
        let tc = sc.change_token();
        sa.write_text("a", sa.change_token()).unwrap();
        assert_eq!(sc.change_token(), tc);
    }

    #[cfg(feature = "dev-hooks")]
    mod selftest {
        use super::*;
        use platform_macos::selftest::clipboard::{run_on, Guard, Snapshot};
        use platform_macos::selftest::{Report, Status};

        #[test]
        fn system_snapshot_restore_roundtrip() {
            let b = Board::new();
            b.raw_items(&[
                &[(TEXT, "satu"), ("public.rtf", "{\\rtf1 a}")],
                &[(TEXT, "dua")],
            ]);
            let before = Snapshot::take(Some(&b.name));
            assert!(!before.is_empty());
            {
                let _g = Guard::new(Some(&b.name));
                b.raw(&[(TEXT, "ditimpa")]);
            }
            assert_eq!(Snapshot::take(Some(&b.name)), before);
        }

        #[test]
        fn system_guard_restores_on_panic() {
            let b = Board::new();
            b.raw(&[(TEXT, "asli")]);
            let before = Snapshot::take(Some(&b.name));
            let name = b.name.clone();
            let r = std::panic::catch_unwind(move || {
                let _g = Guard::new(Some(&name));
                NSPasteboard::pasteboardWithName(&NSString::from_str(&name)).clearContents();
                panic!("uji");
            });
            assert!(r.is_err());
            assert_eq!(Snapshot::take(Some(&b.name)), before);
        }

        #[test]
        fn system_selftest_on_named_board_passes_and_restores() {
            let b = Board::new();
            b.raw(&[(TEXT, "milik pengguna"), ("public.rtf", "{\\rtf1 u}")]);
            let before = Snapshot::take(Some(&b.name));
            let mut r = Report::new("clipboard");
            run_on(&mut r, Some(&b.name));
            for a in &r.actions {
                assert_eq!(a.status, Status::Pass, "{}: {}", a.name, a.detail);
            }
            let names: Vec<_> = r.actions.iter().map(|a| a.name.as_str()).collect();
            assert!(names.contains(&"clipboard-restore"));
            assert_eq!(r.actions.len(), 12, "{names:?}");
            assert_eq!(Snapshot::take(Some(&b.name)), before);
        }

        /// C-1 (review-WS-21-ulang-1): `run_on` memeriksa isi tak terbaca SEBELUM Guard, lalu
        /// berhenti tanpa menyentuh pasteboard. Cabang pasteboard umum (`name.is_none()`) tidak
        /// dites karena akan menyentuh clipboard pengguna.
        #[test]
        fn system_unreadable_content_is_left_intact() {
            let b = Board::new();
            // Tipe dideklarasikan tanpa pemilik/data: dataForType -> nil (mirip promise yang gagal).
            let t0 = autoreleasepool(|_| {
                let pb = b.pb();
                let types = NSArray::from_retained_slice(&[NSString::from_str("com.example.lazy")]);
                let n: isize = unsafe {
                    msg_send![&*pb, declareTypes: &*types, owner: std::ptr::null::<objc2::runtime::AnyObject>()]
                };
                n
            });
            let mut r = Report::new("clipboard");
            run_on(&mut r, Some(&b.name));
            assert_eq!(
                autoreleasepool(|_| b.pb().changeCount()),
                t0,
                "pasteboard disentuh"
            );
            assert_eq!(r.actions.len(), 1);
            assert_eq!(r.actions[0].name, "clipboard-access");
            assert_eq!(r.actions[0].status, Status::Fail);
        }
    }
}
