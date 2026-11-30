//! Tes izin macOS (WS-21 C). Hanya jalur yang aman tanpa dialog: tidak ada `request()` untuk izin
//! yang bisa memicu dialog/membuka Pengaturan; pasteboard umum hanya dibaca `accessBehavior`-nya.
#![cfg(target_os = "macos")]

mod system_permissions {
    use objc2::runtime::NSObjectProtocol;
    use objc2_app_kit::{NSPasteboard, NSPasteboardAccessBehavior as B};
    use platform_macos::permissions::{settings_url, Os};
    use std::io::ErrorKind;
    use tetituts::ports::{OsPermissions, PermKind, PermState};

    #[test]
    fn system_permissions_status_is_stable_and_marks_unknowns() {
        let os = Os::new().unwrap();
        let (a, b) = (os.status(), os.status());
        assert_eq!(a, b, "status berubah antar panggilan");
        for st in [a.post_events, a.listen_events, a.accessibility] {
            assert!(
                matches!(st, PermState::Granted | PermState::Denied),
                "{st:?}"
            );
        }
        assert_eq!(a.local_network, PermState::Unknown);
        // K-31 (WS-80): diisi dari +[CBManager authorization]; nilainya bergantung mesin, tetapi
        // CBManager selalu ada di macOS ≥ 10.15 sehingga tidak boleh Unknown/NotApplicable (C-3).
        assert!(
            !matches!(a.bluetooth, PermState::Unknown | PermState::NotApplicable),
            "{:?}",
            a.bluetooth
        );
    }

    #[test]
    fn system_permissions_pasteboard_follows_access_behavior() {
        let pb = NSPasteboard::generalPasteboard();
        // Hanya membaca accessBehavior (tanpa dialog, tanpa membaca isi).
        let has = pb.respondsToSelector(objc2::sel!(accessBehavior));
        let got = Os::new().unwrap().status().pasteboard;
        if !has {
            assert_eq!(got, PermState::NotApplicable);
            return;
        }
        let b: B = pb.accessBehavior();
        let want = match b {
            B::AlwaysAllow => PermState::Granted,
            B::AlwaysDeny => PermState::Denied,
            B::Default | B::Ask => PermState::NotDetermined,
            _ => PermState::Unknown,
        };
        assert_eq!(got, want);
        assert_ne!(
            got,
            PermState::NotApplicable,
            "OS >= 15.4 punya accessBehavior"
        );
    }

    #[test]
    fn system_permissions_settings_urls() {
        for k in [
            PermKind::PostEvents,
            PermKind::Accessibility,
            PermKind::ListenEvents,
            PermKind::Pasteboard,
        ] {
            let u = settings_url(k).unwrap_or_else(|| panic!("{k:?} tanpa url"));
            assert!(u.starts_with("x-apple.systempreferences:"), "{u}");
        }
        assert_eq!(settings_url(PermKind::LocalNetwork), None);
        assert_eq!(settings_url(PermKind::Bluetooth), None);
    }

    #[test]
    fn system_permissions_request_unsupported_kinds() {
        // Jalur ini langsung Err(Unsupported) tanpa dialog/panel (lihat permissions.rs `request`).
        let os = Os::new().unwrap();
        for k in [PermKind::LocalNetwork, PermKind::Bluetooth] {
            assert_eq!(os.request(k).unwrap_err().kind(), ErrorKind::Unsupported);
        }
    }

    // Tidak ada tes "semua izin Granted" di sini: biner `cargo test` diatribusikan TCC ke aplikasi
    // terminal, bukan ke bundel local.tetituts.desktop. Pemeriksaan izin yang sah = uji-diri bundel
    // (`selftest.sh input` milik WS-20, `selftest.sh clipboard` aksi `clipboard-access`) setelah H-1b.
}
