//! GTK uses XDND on X11 and the compositor's drag protocol on Wayland.
//! Keep GTK out of the headless adapter and the input capture threads.

use std::io;

#[derive(Debug)]
pub struct Drag {
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

impl Drag {
    pub fn new() -> io::Result<Self> {
        #[cfg(feature = "desktop-drag")]
        if gtk::is_initialized_main_thread() {
            return Ok(Self {
                _thread: std::marker::PhantomData,
            });
        }
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(feature = "desktop-drag")]
    pub fn copy(&self, window: &gtk::ApplicationWindow, path: &std::path::Path) -> io::Result<()> {
        use gtk::{gdk, prelude::*};
        use std::{cell::RefCell, rc::Rc};

        let stopped = || io::Error::from(io::ErrorKind::Interrupted);
        let native = window.window().ok_or_else(stopped)?;
        let device = native
            .display()
            .default_seat()
            .and_then(|seat| seat.pointer())
            .ok_or_else(stopped)?;
        let (_, x, y, mask) = native.device_position(&device);
        if !window.is_active()
            || !mask.contains(gdk::ModifierType::BUTTON1_MASK)
            || !path.is_absolute()
        {
            return Err(stopped());
        }
        let targets = gtk::TargetList::new(&[]);
        targets.add_uri_targets(0);
        let uri = gtk::gio::File::for_path(path).uri();
        let context = window
            .drag_begin_with_coordinates(&targets, gdk::DragAction::COPY, 1, None, x, y)
            .ok_or_else(stopped)?;
        context.drag_set_icon_name(
            if path.is_dir() {
                "folder"
            } else {
                "text-x-generic"
            },
            0,
            0,
        );

        // Do not install a permanent drag source on the WebView. Retain the
        // URI through data-get (which can happen *after* drop-performed).
        let active = context.clone();
        let data_id = window.connect_drag_data_get(move |_, drag, data, _, _| {
            if drag == &active {
                let _ = data.set_uris(&[uri.as_str()]);
            }
        });
        let handlers = Rc::new(RefCell::new(None));
        let done = handlers.clone();
        let end_id = window.connect_drag_end(move |window, drag| {
            if drag == &context {
                if let Some((data, end)) = done.take() {
                    window.disconnect(data);
                    window.disconnect(end);
                }
            }
        });
        handlers.replace(Some((data_id, end_id)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_or_worker_thread_never_starts_a_drag() {
        assert!(std::thread::spawn(|| Drag::new().is_err()).join().unwrap());
    }

    #[cfg(feature = "desktop-drag")]
    #[test]
    fn gtk_file_uris_encode_delimiters_and_unicode() {
        use gtk::gio::prelude::*;
        let file = gtk::gio::File::for_path("/tmp/a #1?🌱.txt");
        assert_eq!(file.uri(), "file:///tmp/a%20%231%3F%F0%9F%8C%B1.txt");
    }

    #[cfg(feature = "desktop-drag")]
    #[test]
    #[ignore = "requires an isolated Xvfb display"]
    fn xvfb_gtk_copy_and_cancel() {
        use gtk::{gdk, gio, prelude::*};
        use std::{
            cell::RefCell,
            rc::Rc,
            time::{Duration, Instant},
        };
        use x11rb::{
            connection::Connection,
            protocol::{xproto::*, xtest::ConnectionExt as _},
        };
        crate::x11::xvfb_pid();
        let (conn, screen) = crate::x11::cursor::connect_local().unwrap();
        let root = conn.setup().roots[screen].root;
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
        for (window, x) in [(&target, 410), (&source, 30)] {
            window.set_default_size(260, 180);
            window.move_(x, 50);
            window.show_all();
        }
        let dispatch = |ms| {
            let end = Instant::now() + Duration::from_millis(ms);
            loop {
                while gtk::events_pending() {
                    gtk::main_iteration_do(false);
                }
                if Instant::now() >= end {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let fake = |kind, detail, x| {
            conn.xtest_fake_input(kind, detail, 0, root, x, 122, 0)
                .unwrap()
                .check()
                .unwrap();
            dispatch(35);
        };
        dispatch(100);
        let drag = Drag::new().unwrap();
        let dir = std::env::temp_dir().join(format!("tetituts-dnd-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("résumé #1.txt");
        std::fs::write(&path, b"verified").unwrap();
        for cancel in [true, false] {
            fake(MOTION_NOTIFY_EVENT, 0, 100);
            let child = conn.query_pointer(root).unwrap().reply().unwrap().child;
            conn.set_input_focus(InputFocus::PARENT, child, 0u32)
                .unwrap()
                .check()
                .unwrap();
            dispatch(50);
            assert!(drag.copy(&source, &path).is_err(), "must require a press");
            fake(BUTTON_PRESS_EVENT, 1, 100);
            fake(MOTION_NOTIFY_EVENT, 0, 115);
            drag.copy(&source, &path).unwrap();
            for x in [155, 310, 460, 512] {
                fake(MOTION_NOTIFY_EVENT, 0, x);
            }
            if cancel {
                // Escape on the isolated Xvfb US keyboard.
                fake(KEY_PRESS_EVENT, 9, 512);
                fake(KEY_RELEASE_EVENT, 9, 512);
            }
            fake(BUTTON_RELEASE_EVENT, 1, 512);
            dispatch(300);
            assert_eq!(std::fs::read(&path).unwrap(), b"verified");
            if cancel {
                assert!(received.borrow().is_empty());
            } else {
                assert_eq!(
                    *received.borrow(),
                    vec![gio::File::for_path(&path).uri().to_string()]
                );
            }
        }
        source.close();
        target.close();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
