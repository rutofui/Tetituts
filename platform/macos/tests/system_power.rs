//! Uji sistem `power::Guard` (WS-21 B).
#![cfg(target_os = "macos")]

mod system_power {
    use platform_macos::power::Guard;
    use platform_macos::AdapterOpts;
    use tetituts::ports::PowerHint;

    #[test]
    fn system_power_nested_guards_any_drop_order() {
        let g = Guard::new(&AdapterOpts::new("uji")).unwrap();
        let held: Vec<_> = (0..8).map(|i| g.hold_active(&format!("r{i}"))).collect();
        let mut held = held;
        held.swap(0, 7);
        held.remove(3);
        drop(held);
    }

    #[test]
    fn system_power_empty_reason_and_empty_profile() {
        let g = Guard::new(&AdapterOpts::default()).unwrap();
        drop(g.hold_active(""));
    }

    #[test]
    fn system_power_drop_on_another_thread() {
        let g = Guard::new(&AdapterOpts::new("t")).unwrap();
        let a = g.hold_active("a");
        let b = g.hold_active("b");
        std::thread::spawn(move || drop(a)).join().unwrap();
        drop(b);
    }

    /// Tahan 20 dtk agar `pmset -g assertions`/Activity Monitor bisa diperiksa manual:
    /// `cargo test --test system_power -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn system_power_hold_for_inspection() {
        let g = Guard::new(&AdapterOpts::new("inspeksi")).unwrap();
        let _held = g.hold_active("pemeriksaan manual");
        println!("PID {}", std::process::id());
        std::thread::sleep(std::time::Duration::from_secs(20));
    }
}
