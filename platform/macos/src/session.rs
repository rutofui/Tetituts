//! Peristiwa sesi macOS: kunci layar dan tidur/bangun (`SessionWatch`).
//!
//! KONSTRUKTOR BEKU: `session::Watch::new() -> io::Result<Watch>` (impl `SessionWatch`).
//! Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Sumber peristiwa:
//! - `Locked`/`Unlocked`: `NSDistributedNotificationCenter` `com.apple.screenIsLocked` /
//!   `com.apple.screenIsUnlocked` (tak terdokumentasi resmi, tetapi dipakai luas).
//! - `WillSleep`/`DidWake`: `NSWorkspace.sharedWorkspace.notificationCenter`
//!   `NSWorkspaceWillSleepNotification` / `NSWorkspaceDidWakeNotification` (jalur tanpa ack, K-3).
//! - KEPUTUSAN (cadangan pergantian pengguna): `NSWorkspaceSessionDidResignActiveNotification` /
//!   `...BecomeActive...` juga dihitung sebagai "terkunci" (sesi ini tidak lagi memegang input/layar).
//!   Tiga sumber itu digabung oleh [`Tracker`]: `Locked` hanya keluar pada transisi
//!   terbuka -> terkunci dan `Unlocked` hanya pada terkunci -> terbuka, jadi kunci layar saat
//!   berpindah pengguna tidak menghasilkan peristiwa ganda.
//!
//! Thread/runloop (diselidiki di header SDK, `NSDistributedNotificationCenter.h`):
//! - Notifikasi terdistribusi dikirim lewat runloop MODE UMUM thread UTAMA proses. Aplikasi desktop
//!   menjalankan runloop NSApplication di thread utama, jadi jalur ini bekerja di sana; proses tanpa
//!   runloop (mis. tes) tidak pernah menerimanya. Notifikasi `NSWorkspace` dikirim sistem juga lewat
//!   runloop utama, tetapi posting lokal ke pusat notifikasinya dikirim sinkron di thread pengirim.
//! - Pengamat memakai selector (bukan blok) dengan `NSNotificationSuspensionBehaviorDeliverImmediately`:
//!   NSApplication menunda notifikasi terdistribusi saat aplikasi tidak aktif, dan aplikasi latar
//!   (kontrol dari perangkat lain) hampir selalu tidak aktif; tanpa ini `Unlocked` bisa tertahan
//!   sampai aplikasi diaktifkan.
//! - Penangan hanya `Sender::send` (tidak memblokir); aman di thread utama.
//!
//! Siklus hidup: objek pengamat tidak `Send`, jadi tidak disimpan di `Watch`; ia tinggal di
//! `REGISTRY` (satu per panggilan `watch`). Saat `send` gagal (penerima di-drop) pengamat dilepas dari
//! kedua pusat notifikasi dan ditandai mati; entri mati dibuang pada panggilan `watch` berikutnya.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, sel, AnyThread, DefinedClass};
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceSessionDidBecomeActiveNotification,
    NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationSuspensionBehavior, NSObject,
    NSObjectProtocol, NSString,
};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use tetituts::ports::{SessionEvent, SessionWatch};

const SCREEN_LOCKED: &str = "com.apple.screenIsLocked";
const SCREEN_UNLOCKED: &str = "com.apple.screenIsUnlocked";

/// Peristiwa mentah dari notifikasi (sebelum digabung).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Raw {
    ScreenLocked,
    ScreenUnlocked,
    SessionResigned,
    SessionActive,
    WillSleep,
    DidWake,
}

/// Nama notifikasi -> peristiwa mentah (murni). Nama lain -> `None`.
fn map_name(name: &str) -> Option<Raw> {
    Some(match name {
        SCREEN_LOCKED => Raw::ScreenLocked,
        SCREEN_UNLOCKED => Raw::ScreenUnlocked,
        "NSWorkspaceSessionDidResignActiveNotification" => Raw::SessionResigned,
        "NSWorkspaceSessionDidBecomeActiveNotification" => Raw::SessionActive,
        "NSWorkspaceWillSleepNotification" => Raw::WillSleep,
        "NSWorkspaceDidWakeNotification" => Raw::DidWake,
        _ => return None,
    })
}

/// Penggabung kunci layar + pergantian sesi menjadi `Locked`/`Unlocked` tanpa ganda (murni).
#[derive(Debug, Default)]
struct Tracker {
    screen_locked: bool,
    session_inactive: bool,
}

impl Tracker {
    fn locked(&self) -> bool {
        self.screen_locked || self.session_inactive
    }

    fn apply(&mut self, raw: Raw) -> Option<SessionEvent> {
        let before = self.locked();
        match raw {
            Raw::WillSleep => return Some(SessionEvent::WillSleep),
            Raw::DidWake => return Some(SessionEvent::DidWake),
            Raw::ScreenLocked => self.screen_locked = true,
            Raw::ScreenUnlocked => self.screen_locked = false,
            Raw::SessionResigned => self.session_inactive = true,
            Raw::SessionActive => self.session_inactive = false,
        }
        match (before, self.locked()) {
            (false, true) => Some(SessionEvent::Locked),
            (true, false) => Some(SessionEvent::Unlocked),
            _ => None,
        }
    }
}

struct Ivars {
    tx: Sender<SessionEvent>,
    tracker: Mutex<Tracker>,
    dead: AtomicBool,
    detached: AtomicBool,
}

define_class!(
    // SAFETY: superclass NSObject tanpa syarat subclassing; kelas ini tidak mengimplementasikan Drop.
    #[unsafe(super(NSObject))]
    #[ivars = Ivars]
    struct SessionObserver;

    impl SessionObserver {
        #[unsafe(method(tetitutsNotify:))]
        fn notify(&self, notification: &NSNotification) {
            if self.ivars().dead.load(Ordering::Acquire) {
                return;
            }
            let name = notification.name().to_string();
            let Some(raw) = map_name(&name) else { return };
            let event = match self.ivars().tracker.lock() {
                Ok(mut t) => t.apply(raw),
                Err(p) => p.into_inner().apply(raw),
            };
            if let Some(event) = event {
                if self.ivars().tx.send(event).is_err() {
                    self.unregister();
                }
            }
        }
    }

    unsafe impl NSObjectProtocol for SessionObserver {}
);

impl SessionObserver {
    fn new(tx: Sender<SessionEvent>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Ivars {
            tx,
            tracker: Mutex::new(Tracker::default()),
            dead: AtomicBool::new(false),
            detached: AtomicBool::new(false),
        });
        // SAFETY: `init` milik NSObject; objek sudah dialokasikan dengan ivars.
        unsafe { objc2::msg_send![super(this), init] }
    }

    /// Lepas dari kedua pusat notifikasi dan tandai mati (idempoten).
    fn unregister(&self) {
        if self.ivars().dead.swap(true, Ordering::AcqRel) {
            return;
        }
        let obj: &AnyObject = self;
        // SAFETY: `obj` hidup selama pemanggilan; removeObserver aman-utas dan tidak apa-apa bila
        // pengamat belum/sudah tidak terdaftar.
        unsafe {
            NSDistributedNotificationCenter::defaultCenter().removeObserver(obj);
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .removeObserver(obj);
        }
        // Only allow the registry to release us after both centers detached.
        self.ivars().detached.store(true, Ordering::Release);
    }

    fn is_dead(&self) -> bool {
        self.ivars().detached.load(Ordering::Acquire)
    }
}

/// Pembungkus agar pengamat bisa tinggal di `static`.
struct Registered(Retained<SessionObserver>);

// SAFETY: ivars (`Sender`, `Mutex`, `AtomicBool`) Send+Sync; pesan yang dikirim ke objek ini
// (`removeObserver:` pada pusat notifikasi dan penangan) aman-utas; objek NSObject biasa boleh
// dilepas (release) dari thread mana pun.
unsafe impl Send for Registered {}

static REGISTRY: Mutex<Vec<Registered>> = Mutex::new(Vec::new());

fn registry() -> std::sync::MutexGuard<'static, Vec<Registered>> {
    REGISTRY.lock().unwrap_or_else(|p| p.into_inner())
}

/// Jumlah pengamat hidup (untuk tes).
#[cfg(test)]
fn live_observers() -> usize {
    registry().iter().filter(|r| !r.0.is_dead()).count()
}

#[derive(Debug)]
pub struct Watch {
    _private: (),
}

impl Watch {
    pub fn new() -> io::Result<Watch> {
        Ok(Watch { _private: () })
    }
}

fn current_session() -> Tracker {
    let Some(session) = objc2_core_graphics::CGSessionCopyCurrentDictionary() else {
        return Tracker {
            screen_locked: true,
            session_inactive: true,
        };
    };
    // SAFETY: CFDictionary is toll-free bridged with NSDictionary. Keep the
    // retained dictionary alive and check value types before using them.
    let values = unsafe {
        &*std::ptr::from_ref(&*session)
            .cast::<objc2_foundation::NSDictionary<NSString, AnyObject>>()
    };
    let flag = |key: &str| {
        values
            .objectForKey(&NSString::from_str(key))
            .and_then(|v| v.downcast::<objc2_foundation::NSNumber>().ok())
            .map(|n| n.boolValue())
    };
    Tracker {
        screen_locked: flag("CGSSessionScreenIsLocked").unwrap_or(false),
        session_inactive: !flag("kCGSSessionOnConsoleKey").unwrap_or(false),
    }
}

impl SessionWatch for Watch {
    fn requires_initial_state(&self) -> bool {
        true
    }

    /// Mendaftarkan pengamat lalu kembali segera; peristiwa dikirim dari thread pengiriman
    /// notifikasi (lihat komentar modul).
    fn watch(&self, events: Sender<SessionEvent>) {
        let observer = SessionObserver::new(events);
        let obj: &AnyObject = &observer;
        let sel = sel!(tetitutsNotify:);
        let dist = NSDistributedNotificationCenter::defaultCenter();
        for name in [SCREEN_LOCKED, SCREEN_UNLOCKED] {
            // SAFETY: `obj` menanggapi `tetitutsNotify:`; pusat tidak me-retain pengamat, objek
            // dijaga hidup oleh `REGISTRY` sampai `unregister`.
            unsafe {
                dist.addObserver_selector_name_object_suspensionBehavior(
                    obj,
                    sel,
                    Some(&NSString::from_str(name)),
                    None,
                    NSNotificationSuspensionBehavior::DeliverImmediately,
                );
            }
        }
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: statis konstanta AppKit sah; selector sama seperti di atas.
        unsafe {
            for name in [
                NSWorkspaceWillSleepNotification,
                NSWorkspaceDidWakeNotification,
                NSWorkspaceSessionDidResignActiveNotification,
                NSWorkspaceSessionDidBecomeActiveNotification,
            ] {
                center.addObserver_selector_name_object(obj, sel, Some(name), None);
            }
        }
        {
            let mut tracker = observer
                .ivars()
                .tracker
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *tracker = current_session();
            let initial = if tracker.locked() {
                SessionEvent::Locked
            } else {
                SessionEvent::Unlocked
            };
            let _ = observer.ivars().tx.send(initial);
        }
        let mut reg = registry();
        reg.retain(|r| !r.0.is_dead());
        reg.push(Registered(observer));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn names_map_to_raw_events() {
        assert_eq!(
            map_name("com.apple.screenIsLocked"),
            Some(Raw::ScreenLocked)
        );
        assert_eq!(
            map_name("com.apple.screenIsUnlocked"),
            Some(Raw::ScreenUnlocked)
        );
        assert_eq!(map_name("lain"), None);
        assert_eq!(map_name(""), None);
    }

    #[test]
    fn appkit_constants_map_as_expected() {
        // SAFETY: membaca statis konstanta AppKit.
        let (sleep, wake, resign, active) = unsafe {
            (
                NSWorkspaceWillSleepNotification.to_string(),
                NSWorkspaceDidWakeNotification.to_string(),
                NSWorkspaceSessionDidResignActiveNotification.to_string(),
                NSWorkspaceSessionDidBecomeActiveNotification.to_string(),
            )
        };
        assert_eq!(map_name(&sleep), Some(Raw::WillSleep));
        assert_eq!(map_name(&wake), Some(Raw::DidWake));
        assert_eq!(map_name(&resign), Some(Raw::SessionResigned));
        assert_eq!(map_name(&active), Some(Raw::SessionActive));
    }

    #[test]
    fn tracker_dedups_lock_and_user_switch() {
        let mut t = Tracker::default();
        assert_eq!(t.apply(Raw::ScreenLocked), Some(SessionEvent::Locked));
        assert_eq!(t.apply(Raw::ScreenLocked), None);
        // Pergantian pengguna saat sudah terkunci: tidak ada peristiwa baru.
        assert_eq!(t.apply(Raw::SessionResigned), None);
        assert_eq!(t.apply(Raw::ScreenUnlocked), None);
        assert_eq!(t.apply(Raw::SessionActive), Some(SessionEvent::Unlocked));
        assert_eq!(t.apply(Raw::SessionActive), None);
        assert_eq!(t.apply(Raw::ScreenUnlocked), None);
        // Tidur/bangun selalu diteruskan dan tidak mengubah status kunci.
        assert_eq!(t.apply(Raw::WillSleep), Some(SessionEvent::WillSleep));
        assert_eq!(t.apply(Raw::DidWake), Some(SessionEvent::DidWake));
        assert_eq!(t.apply(Raw::SessionResigned), Some(SessionEvent::Locked));
    }

    #[test]
    fn dropped_receiver_unregisters_observer_and_later_posts_do_not_panic() {
        let w = Watch::new().unwrap();
        let (tx, rx) = channel();
        w.watch(tx);
        assert!(matches!(
            rx.try_recv(),
            Ok(SessionEvent::Locked | SessionEvent::Unlocked)
        ));
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: konstanta AppKit sah; posting lokal ke pusat notifikasi proses ini.
        let post = || unsafe {
            center.postNotificationName_object(NSWorkspaceWillSleepNotification, None)
        };
        let before = live_observers();
        post();
        assert_eq!(rx.try_recv(), Ok(SessionEvent::WillSleep));
        drop(rx);
        post(); // send gagal -> pengamat dilepas
        assert_eq!(live_observers(), before - 1);
        post(); // tidak panik, tidak ada pengamat
                // Panggilan watch berikutnya membuang entri mati.
        w.watch(channel().0);
        assert!(registry().iter().all(|r| !r.0.is_dead()));
    }
}
