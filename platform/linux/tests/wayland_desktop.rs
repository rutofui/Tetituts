//! Real Wayland protocol coverage without access to the user's compositor.
//! Run this test as a regular user with Sway and wl-clipboard installed.
#![cfg(all(target_os = "linux", feature = "wayland"))]

use platform_linux::{
    wayland::{clipboard::System, monitors::Provider},
    AdapterOpts,
};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tetituts::ports::{ClipCaps, ClipContent, ClipWriteError, ClipboardBackend, MonitorProvider};

struct Compositor(Child);

impl Drop for Compositor {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "No response from the private Wayland compositor"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn isolated(cmd: &mut Command, dir: &Path) {
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir)
        .env("XDG_RUNTIME_DIR", dir)
        .env("XDG_SESSION_TYPE", "wayland")
        .env("GDK_BACKEND", "wayland")
        .env("NO_AT_BRIDGE", "1")
        .env("GSETTINGS_BACKEND", "memory")
        .env("WLR_BACKENDS", "headless")
        .env("WLR_HEADLESS_OUTPUTS", "1")
        .env("WLR_RENDERER", "pixman")
        .env("WLR_LIBINPUT_NO_DEVICES", "1")
        .env("LANG", "C.UTF-8");
}

#[test]
#[ignore = "requires Sway, wl-clipboard and an unprivileged Linux user"]
fn private_wayland_desktop() {
    // Fresh process so the display is set before starting any worker thread.
    if let Some(dir) = std::env::var_os("TETITUTS_TEST_COMPOSITOR") {
        let dir = PathBuf::from(dir);
        assert_eq!(
            std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
            Some(dir.as_os_str())
        );
        assert_eq!(std::env::var("WAYLAND_DISPLAY").unwrap(), "wayland-1");
        assert!(dir.join("sway-test.conf").is_file());
        let ipc = PathBuf::from(std::env::var_os("SWAYSOCK").unwrap());
        assert_eq!(ipc.parent(), Some(dir.as_path()));
        #[cfg(feature = "desktop-drag")]
        gtk_drag(&dir);
        return exchange();
    }

    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("sway-test.conf");
    std::fs::write(&config, "xwayland disable\noutput * mode 1280x720\n").unwrap();
    let mut sway = Command::new("sway");
    isolated(&mut sway, dir.path());
    let mut server = Compositor(
        sway.arg("-c")
            .arg(&config)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    until(|| {
        assert!(
            server.0.try_wait().unwrap().is_none(),
            "Sway exited during startup"
        );
        dir.path().join("wayland-1").exists()
            && std::fs::read_dir(dir.path())
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("sway-ipc."))
    });
    let ipc = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .find(|item| item.file_name().to_string_lossy().starts_with("sway-ipc."))
        .expect("private Sway control socket");
    let mut check = Command::new(std::env::current_exe().unwrap());
    isolated(&mut check, dir.path());
    let status = check
        .env("TETITUTS_TEST_COMPOSITOR", dir.path())
        .env("SWAYSOCK", ipc.path())
        .env("WAYLAND_DISPLAY", "wayland-1")
        .args([
            "--ignored",
            "--exact",
            "private_wayland_desktop",
            "--nocapture",
        ])
        .status()
        .unwrap();
    assert!(status.success(), "Wayland client failed");
}

fn exchange() {
    assert!(platform_linux::wayland::available());
    let displays = Provider::new().unwrap();
    let screens = displays.monitors().unwrap();
    assert_eq!(screens.len(), 1);
    assert_eq!((screens[0].w, screens[0].h), (1280, 720));
    assert!(screens[0].primary);
    let (tx, rx) = std::sync::mpsc::channel();
    displays.watch(tx);
    let change = Command::new("swaymsg")
        .args(["-q", "output * mode 1440x900"])
        .status()
        .unwrap();
    assert!(change.success());
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    until(|| {
        displays
            .monitors()
            .unwrap()
            .first()
            .is_some_and(|m| (m.w, m.h) == (1440, 900))
    });

    let mut a = System::new(&AdapterOpts::new("sender")).unwrap();
    let mut b = System::new(&AdapterOpts::new("receiver")).unwrap();
    let required = ClipCaps {
        text: true,
        files: true,
    };
    assert_eq!(a.caps(), required);
    assert_eq!(b.caps(), required);
    let original = b.change_token();
    let text = "Warna 🌱 — 日本語";
    let ours = a.write_text(text, a.change_token()).unwrap();
    until(|| b.change_token() != original);
    assert!(b.peek().unwrap().ours);
    assert_eq!(b.read().unwrap().content, ClipContent::Text(text.into()));
    assert!(matches!(
        b.write_text("obsolete", original),
        Err(ClipWriteError::Changed)
    ));
    let paste = Command::new("wl-paste")
        .args(["--no-newline", "--type", "text/plain"])
        .output()
        .unwrap();
    assert!(paste.status.success());
    assert_eq!(paste.stdout, text.as_bytes());

    let before = b.change_token();
    let full = "🙂".repeat(tetituts::clipboard::MAX_TEXT_BYTES / 4);
    let ours = a.write_text(&full, ours).unwrap();
    until(|| b.change_token() != before);
    assert_eq!(b.read().unwrap().content, ClipContent::Text(full));

    let paths = vec![
        PathBuf::from("/tmp/résumé #1.txt"),
        PathBuf::from("/tmp/🌱"),
    ];
    let files = b.write_files(&paths, b.change_token()).unwrap();
    until(|| a.change_token() != ours);
    assert!(!a.clear_if_token(ours).unwrap());
    assert_eq!(a.read().unwrap().content, ClipContent::Files(paths));
    assert!(b.clear_if_token(files).unwrap());
    until(|| a.peek().unwrap().kind.is_none());
    // Sway can close its socket before acknowledging exit. Verify the
    // disconnect from the adapters instead of depending on the exit reply.
    let _ = Command::new("swaymsg")
        .args(["-q", "exit"])
        .output()
        .unwrap();
    until(|| displays.monitors().unwrap().is_empty() && a.caps() == ClipCaps::default());
    assert_eq!(a.change_token(), 0);
    assert!(a.read().is_err());
}

/// Both windows are tiled side by side on the private 1280 × 720 output.
/// Use the compositor's pointer so the drag needs a real Wayland press serial.
#[cfg(feature = "desktop-drag")]
fn gtk_drag(dir: &Path) {
    use gtk::{gdk, gio, prelude::*};
    use std::{
        cell::RefCell,
        os::{fd::AsFd, unix::net::UnixStream},
        rc::Rc,
    };
    use wayland_client::{
        delegate_noop,
        globals::{registry_queue_init, GlobalListContents},
        protocol::{wl_pointer::ButtonState, wl_registry, wl_seat::WlSeat},
        Connection, Dispatch, QueueHandle,
    };
    use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
        zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1 as Keyboards,
        zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1 as Keyboard,
    };
    use wayland_protocols_wlr::virtual_pointer::v1::client::{
        zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1 as Pointers,
        zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1 as Pointer,
    };

    struct Seat;
    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Seat {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    delegate_noop!(Seat: ignore Pointers);
    delegate_noop!(Seat: ignore Pointer);
    delegate_noop!(Seat: ignore WlSeat);
    delegate_noop!(Seat: ignore Keyboards);
    delegate_noop!(Seat: ignore Keyboard);
    let socket = UnixStream::connect(dir.join("wayland-1")).unwrap();
    let conn = Connection::from_socket(socket).unwrap();
    let (globals, mut queue) = registry_queue_init::<Seat>(&conn).unwrap();
    let qh = queue.handle();
    let manager: Pointers = globals.bind(&qh, 1..=2, ()).unwrap();
    let seat: WlSeat = globals.bind(&qh, 1..=7, ()).unwrap();
    let pointer = manager.create_virtual_pointer(Some(&seat), &qh, ());
    // A headless seat has no keyboard focus until a keymap is attached.
    let keys: Keyboards = globals.bind(&qh, 1..=1, ()).unwrap();
    let keyboard = keys.create_virtual_keyboard(&seat, &qh, ());
    let layout = b"xkb_keymap { \
        xkb_keycodes { include \"evdev+aliases(qwerty)\" }; \
        xkb_types { include \"complete\" }; \
        xkb_compatibility { include \"complete\" }; \
        xkb_symbols { include \"pc+us\" }; };\0";
    let keymap = dir.join("keymap");
    std::fs::write(&keymap, layout).unwrap();
    keyboard.keymap(
        1,
        std::fs::File::open(&keymap).unwrap().as_fd(),
        layout.len() as u32,
    );
    queue.roundtrip(&mut Seat).unwrap();

    gtk::init().unwrap();
    let app = gtk::Application::new(None, gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let source = gtk::ApplicationWindow::new(&app);
    let target = gtk::ApplicationWindow::new(&app);
    let received = Rc::new(RefCell::new(Vec::new()));
    let copy = received.clone();
    target.drag_dest_set(
        gtk::DestDefaults::ALL,
        &[gtk::TargetEntry::new(
            "text/uri-list",
            gtk::TargetFlags::empty(),
            1,
        )],
        gdk::DragAction::COPY,
    );
    target.connect_drag_data_received(move |_, _, _, _, data, _, _| {
        copy.borrow_mut()
            .extend(data.uris().iter().map(|uri| uri.to_string()));
    });
    let dispatch = |ms| {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    for window in [&source, &target] {
        window.set_default_size(320, 200);
        window.show_all();
        until(|| {
            dispatch(10);
            window.is_mapped() && window.is_active()
        });
    }
    let ended = Rc::new(std::cell::Cell::new(false));
    let signal = ended.clone();
    source.connect_drag_end(move |_, _| signal.set(true));
    let start = Instant::now();
    let step = |x, button| {
        let ms = start.elapsed().as_millis() as u32;
        pointer.motion_absolute(ms, x, 360, 1280, 720);
        if let Some(state) = button {
            pointer.button(ms, 0x110, state); // BTN_LEFT
        }
        pointer.frame();
        conn.flush().unwrap();
        dispatch(65);
    };
    let path = dir.join("résumé #1.txt");
    std::fs::write(&path, b"verified").unwrap();
    let drag = platform_linux::drag::Drag::new().unwrap();
    for cancel in [true, false] {
        ended.set(false);
        step(320, None);
        assert!(drag.copy(&source, &path).is_err(), "must require a press");
        step(320, Some(ButtonState::Pressed));
        step(345, None);
        assert!(source.is_active());
        drag.copy(&source, &path).unwrap();
        for x in [402, 570, 721, 960] {
            step(x, None);
        }
        // Releasing outside the accepting window must leave no drop behind.
        let x = if cancel { 320 } else { 960 };
        step(x, None);
        step(x, Some(ButtonState::Released));
        until(|| {
            dispatch(10);
            ended.get()
        });
        assert_eq!(std::fs::read(&path).unwrap(), b"verified");
        if cancel {
            assert!(received.borrow().is_empty());
        } else {
            assert_eq!(
                *received.borrow(),
                [gio::File::for_path(&path).uri().to_string()]
            );
        }
    }
    source.close();
    target.close();
    pointer.destroy();
    manager.destroy();
    keyboard.destroy();
    queue.roundtrip(&mut Seat).unwrap();
}
