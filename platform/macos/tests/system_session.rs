//! Uji sistem `session::Watch` (WS-21 B). TIDAK mem-post notifikasi terdistribusi (seluruh sistem
//! akan menerimanya); hanya ke pusat notifikasi NSWorkspace milik proses ini. Kunci layar nyata
//! diuji WS-60.
#![cfg(target_os = "macos")]

mod system_session {
    use objc2_app_kit::{
        NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceSessionDidBecomeActiveNotification,
        NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification,
    };
    use objc2_foundation::NSNotificationName;
    use platform_macos::session::Watch;
    use std::sync::mpsc::{channel, TryRecvError};
    use std::time::{Duration, Instant};
    use tetituts::ports::{SessionEvent, SessionWatch};

    fn post(name: &NSNotificationName) {
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: posting lokal ke pusat notifikasi proses ini; tanpa objek pengirim.
        unsafe { center.postNotificationName_object(name, None) };
    }

    #[test]
    fn system_session_watch_returns_immediately() {
        let t0 = Instant::now();
        Watch::new().unwrap().watch(channel().0);
        assert!(t0.elapsed() < Duration::from_millis(500));
    }

    /// Satu tes berurutan: registri pengamat bersifat proses-global, jadi tes paralel akan
    /// saling menerima kiriman.
    #[test]
    fn system_session_workspace_events_are_delivered_then_observer_released() {
        let (tx, rx) = channel();
        Watch::new().unwrap().watch(tx);
        assert!(matches!(
            rx.try_recv(),
            Ok(SessionEvent::Locked | SessionEvent::Unlocked)
        ));
        // SAFETY: membaca statis konstanta AppKit.
        unsafe {
            post(NSWorkspaceWillSleepNotification);
            assert_eq!(rx.try_recv(), Ok(SessionEvent::WillSleep));
            post(NSWorkspaceDidWakeNotification);
            assert_eq!(rx.try_recv(), Ok(SessionEvent::DidWake));
            // Pergantian pengguna = Locked/Unlocked cadangan, tanpa ganda.
            post(NSWorkspaceSessionDidResignActiveNotification);
            assert_eq!(rx.try_recv(), Ok(SessionEvent::Locked));
            post(NSWorkspaceSessionDidResignActiveNotification);
            assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
            post(NSWorkspaceSessionDidBecomeActiveNotification);
            assert_eq!(rx.try_recv(), Ok(SessionEvent::Unlocked));
            // Penerima di-drop: post berikutnya tidak panik (pengamat dilepas saat send gagal).
            drop(rx);
            post(NSWorkspaceWillSleepNotification);
            post(NSWorkspaceWillSleepNotification);
        }
    }
}
