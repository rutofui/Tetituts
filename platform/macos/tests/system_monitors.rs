//! Uji sistem `monitors::Provider` terhadap layar nyata (WS-21 B). Mac tanpa layar: daftar kosong, tanpa panik.
#![cfg(target_os = "macos")]

mod system_monitors {
    use platform_macos::display;
    use platform_macos::monitors::Provider;
    use std::sync::mpsc::{channel, RecvTimeoutError};
    use std::time::{Duration, Instant};
    use tetituts::ports::MonitorProvider;
    use tetituts::proto::MAX_MONITOR_ID_BYTES;

    fn is_upper_uuid(s: &str) -> bool {
        let parts: Vec<&str> = s.split('-').collect();
        s.len() == 36
            && parts.iter().map(|p| p.len()).collect::<Vec<_>>() == [8, 4, 4, 4, 12]
            && s.chars()
                .all(|c| c == '-' || c.is_ascii_digit() || ('A'..='F').contains(&c))
    }

    #[test]
    fn system_monitors_are_valid_and_match_display_module() {
        let list = Provider::new().unwrap().monitors().unwrap();
        if list.is_empty() {
            return; // Mac tanpa layar (CI): kemampuan kosong, bukan galat.
        }
        assert_eq!(list.iter().filter(|m| m.primary).count(), 1, "{list:?}");
        assert!(list[0].primary, "utama harus pertama: {list:?}");
        for m in &list {
            assert!(is_upper_uuid(&m.id), "{}", m.id);
            assert!(m.id.len() <= MAX_MONITOR_ID_BYTES);
            let id = display::display_for(&m.id).unwrap_or_else(|| panic!("tak cocok: {}", m.id));
            assert_eq!(m.primary, id == display::main_display());
            assert!(m.w > 0 && m.h > 0, "{m:?}");
            assert!(m.scale_milli >= 1000, "{m:?}");
        }
        let mut ids: Vec<_> = list.iter().map(|m| m.id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), list.len(), "id ganda");
    }

    #[test]
    fn system_monitors_order_is_deterministic() {
        let p = Provider::new().unwrap();
        assert_eq!(p.monitors().unwrap(), p.monitors().unwrap());
    }

    #[test]
    fn system_monitors_watch_returns_immediately_and_stays_quiet_without_change() {
        let p = Provider::new().unwrap();
        let (tx, rx) = channel();
        let t0 = Instant::now();
        p.watch(tx);
        assert!(t0.elapsed() < Duration::from_millis(500), "watch memblokir");
        match rx.recv_timeout(Duration::from_secs(3)) {
            Err(RecvTimeoutError::Timeout) => {}
            other => panic!("notifikasi palsu: {other:?}"),
        }
        // Receiver di-drop lalu Provider di-drop: thread latar berhenti sendiri (dibuktikan tes
        // unit `monitors::tests::dropping_provider_stops_real_watch_thread`); di sini tidak menggantung.
        drop(rx);
        drop(p);
    }

    /// Mencetak daftar untuk dibandingkan dengan `MacProbe status`:
    /// `cargo test --test system_monitors -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn system_monitors_print() {
        for m in Provider::new().unwrap().monitors().unwrap() {
            println!("MONITOR {m:?}");
        }
    }
}
