//! Injeksi input X11 lewat XTEST (salinan `desktop/src/x11_input.rs::X11Input` dibungkus `InputSink`, K-1).
//! Pemanggil memegang otorisasi lokal dan memvalidasi lease sebelum dispatch. Permintaan bertanda
//! `check` sinkron: server X yang macet dapat menunda dispatch dan pembersihan lease; koneksi
//! terputus dapat membuat pengiriman sebuah event tak diketahui.
//!
//! Aturan K-1/F-5: `MoveTo` -> `Ok(())` + `unsupported_count` (XTEST relatif saja untuk sekarang);
//! kontrol/tuts tak terpetakan -> `Ok(())` + hitung (BUKAN `Err`); scroll 1/120 takik lewat
//! `scroll::ScrollAccum`. Penolakan XWayland / display non-lokal / sesi bukan X11 asli dipertahankan
//! (`arm` -> `Unsupported`).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `x11::inject::Sink::arm() -> io::Result<Sink>`  (impl `InputSink`)
//! Pengisi: WS-71. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use super::held::{cleanup_pending, release_all};
use super::keymap::{key_name, logical_button};
use super::scroll::ScrollAccum;
use super::{local_display, motion_delta};
use std::collections::BTreeMap;
use std::env;
use std::io;
use tetituts::lease::{Control, Input};
use tetituts::ports::{InputSink, SinkCaps};
use tetituts::proto::MonitorInfo;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{ConnectionExt as _, Device};
use x11rb::protocol::xkb::{ConnectionExt as _, NameDetail, ID};
use x11rb::protocol::xproto::{
    ConnectionExt as _, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, KEY_PRESS_EVENT,
    KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

pub struct Sink {
    connection: RustConnection,
    keys: BTreeMap<[u8; 4], u8>,
    held: BTreeMap<Control, u8>,
    scroll_release: Option<u8>,
    scroll: ScrollAccum,
    monitors: Vec<MonitorInfo>,
    unsupported: u64,
}

fn x11_error(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("X11 input: {error}"))
}

fn refuse(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.to_string())
}

fn invalid(message: &str) -> io::Error {
    io::Error::other(format!("X11 input: {message}"))
}

impl Sink {
    /// Panggil setelah mendapat otorisasi lokal eksplisit untuk sesi ini.
    pub fn arm() -> io::Result<Sink> {
        if env::var("XDG_SESSION_TYPE").as_deref() != Ok("x11")
            || env::var_os("WAYLAND_DISPLAY").is_some()
            || env::var_os("WAYLAND_SOCKET").is_some()
        {
            return Err(refuse("X11 input requires a native X11 session"));
        }
        let display = env::var("DISPLAY").map_err(|_| refuse("Missing local X11 display"))?;
        let display = local_display(&display)
            .ok_or_else(|| refuse("X11 input requires a local Unix display"))?;
        let (connection, _) = x11rb::connect(Some(&display)).map_err(x11_error)?;
        let xwayland = connection
            .query_extension(b"XWAYLAND")
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        if xwayland.present {
            return Err(refuse("XWayland cannot provide native X11 input"));
        }
        connection
            .xinput_xi_query_version(2, 0)
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        let devices = connection
            .xinput_xi_query_device(Device::ALL)
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        if devices
            .infos
            .iter()
            .any(|device| device.name.starts_with(b"xwayland-"))
        {
            return Err(refuse("XWayland cannot provide native X11 input"));
        }
        let version = connection
            .xtest_get_version(2, 2)
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        if (version.major_version, version.minor_version) < (2, 2) {
            return Err(refuse("X11 input requires XTEST 2.2 or newer"));
        }
        let xkb = connection
            .xkb_use_extension(1, 0)
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        if !xkb.supported {
            return Err(refuse("X11 input requires XKB physical key names"));
        }
        let names = connection
            .xkb_get_names(ID::USE_CORE_KBD.into(), NameDetail::KEY_NAMES)
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        let setup = connection.setup();
        let mut keys = BTreeMap::new();
        for (index, key) in names
            .value_list
            .key_names
            .ok_or_else(|| invalid("Missing XKB physical key names"))?
            .into_iter()
            .enumerate()
        {
            let code = u8::try_from(usize::from(names.first_key) + index)
                .ok()
                .filter(|code| (setup.min_keycode..=setup.max_keycode).contains(code))
                .ok_or_else(|| invalid("Invalid XKB keycode"))?;
            if key.name != [0; 4] && keys.insert(key.name, code).is_some() {
                return Err(invalid("Ambiguous XKB physical key name"));
            }
        }
        if !keys.contains_key(b"AC01") {
            return Err(refuse("Unsupported XKB physical keyboard mapping"));
        }
        Ok(Sink {
            connection,
            keys,
            held: BTreeMap::new(),
            scroll_release: None,
            scroll: ScrollAccum::new(),
            monitors: Vec::new(),
            unsupported: 0,
        })
    }

    /// Daftar monitor terakhir dari `set_monitors` (dipakai `MoveTo` absolut oleh WS-71).
    pub fn monitors(&self) -> &[MonitorInfo] {
        &self.monitors
    }

    fn release_scroll(&mut self) -> io::Result<()> {
        if let Some(code) = self.scroll_release {
            self.event(BUTTON_RELEASE_EVENT, code, 0, 0)?;
            self.scroll_release = None;
        }
        Ok(())
    }

    fn pointer_button(&self, logical: u8) -> io::Result<Option<u8>> {
        let reply = self
            .connection
            .get_pointer_mapping()
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        Ok(reply
            .map
            .iter()
            .position(|&mapped| mapped == logical)
            .and_then(|index| u8::try_from(index + 1).ok()))
    }

    /// Permintaan bertanda `check` memastikan server X menerima event.
    fn event(&self, kind: u8, detail: u8, dx: i16, dy: i16) -> io::Result<()> {
        event_on(&self.connection, kind, detail, dx, dy)
    }

    /// Kode X untuk kontrol, atau `None` bila tak terpetakan.
    fn code_for(&self, control: Control) -> io::Result<Option<u8>> {
        match control {
            Control::Key(key) => Ok(key_name(key).and_then(|name| self.keys.get(name).copied())),
            Control::Button(button) => match logical_button(button) {
                Some(button) => self.pointer_button(button),
                None => Ok(None),
            },
        }
    }
}

fn event_on(connection: &RustConnection, kind: u8, detail: u8, dx: i16, dy: i16) -> io::Result<()> {
    connection
        .xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, x11rb::NONE, dx, dy, 0)
        .map_err(x11_error)?
        .check()
        .map_err(x11_error)
}

fn control_event(control: Control, pressed: bool) -> u8 {
    match (control, pressed) {
        (Control::Key(_), true) => KEY_PRESS_EVENT,
        (Control::Key(_), false) => KEY_RELEASE_EVENT,
        (Control::Button(_), true) => BUTTON_PRESS_EVENT,
        (Control::Button(_), false) => BUTTON_RELEASE_EVENT,
    }
}

impl InputSink for Sink {
    fn caps(&self) -> SinkCaps {
        SinkCaps {
            pointer_absolute: false,
            keyboard: true,
            buttons: true,
            scroll: true,
        }
    }

    fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
        self.monitors = monitors.to_vec();
    }

    fn dispatch(&mut self, input: Input) -> io::Result<()> {
        match input {
            Input::Down(control) if !self.held.contains_key(&control) => {
                let Some(code) = self.code_for(control)? else {
                    self.unsupported += 1;
                    return Ok(());
                };
                self.event(control_event(control, true), code, 0, 0)?;
                self.held.insert(control, code);
            }
            Input::Up(control) => {
                if let Some(&code) = self.held.get(&control) {
                    self.event(control_event(control, false), code, 0, 0)?;
                    self.held.remove(&control);
                }
            }
            Input::Motion { dx, dy } => {
                self.event(MOTION_NOTIFY_EVENT, 1, motion_delta(dx), motion_delta(dy))?;
            }
            Input::Scroll { dx, dy } => {
                self.release_scroll()?;
                for (button, steps) in self.scroll.push(dx, dy) {
                    if steps == 0 {
                        continue;
                    }
                    let Some(code) = self.pointer_button(button)? else {
                        self.unsupported += 1;
                        continue;
                    };
                    for _ in 0..steps {
                        self.event(BUTTON_PRESS_EVENT, code, 0, 0)?;
                        self.scroll_release = Some(code);
                        self.release_scroll()?;
                    }
                }
            }
            Input::MoveTo { .. } => self.unsupported += 1,
            Input::Down(_) => {}
        }
        Ok(())
    }

    fn unsupported_count(&self) -> u64 {
        self.unsupported
    }

    fn cleanup_pending(&self) -> bool {
        cleanup_pending(self.scroll_release, &self.held)
    }

    /// Melepas semua tuts/tombol tertahan (yang gagal tetap tercatat; galat pertama dikembalikan
    /// setelah semua dicoba), lalu pelepasan roda tertunda, dan membuang sisa akumulator scroll.
    fn finish_cleanup(&mut self) -> io::Result<()> {
        let connection = &self.connection;
        let held_result = release_all(&mut self.held, |control, code| {
            event_on(connection, control_event(control, false), code, 0, 0)
        });
        let scroll_result = self.release_scroll();
        self.scroll.reset();
        held_result.and(scroll_result)
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        // Upaya terbaik: jangan tinggalkan tuts/tombol tertahan di server X.
        let held: Vec<(Control, u8)> = self.held.iter().map(|(c, k)| (*c, *k)).collect();
        for (control, code) in held {
            let _ = self.event(control_event(control, false), code, 0, 0);
        }
        let _ = self.release_scroll();
    }
}
