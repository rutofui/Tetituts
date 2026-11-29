//! Destination-side XTEST posting. The caller authorizes the local session,
//! validates the lease before dispatch, and applies its releases on revocation.
//! Checked requests are synchronous. A stalled X server can delay dispatch and
//! lease cleanup. A lost connection can leave an event's delivery unknown.

use std::collections::BTreeMap;
use std::env;
use tetituts::lease::{Control, Input};
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{ConnectionExt as _, Device};
use x11rb::protocol::xkb::{ConnectionExt as _, NameDetail, ID};
use x11rb::protocol::xproto::{
    ConnectionExt as _, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, KEY_PRESS_EVENT,
    KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

const MAX_SCROLL_STEPS: u32 = 8;

pub struct X11Input {
    connection: RustConnection,
    keys: BTreeMap<[u8; 4], u8>,
    held: BTreeMap<Control, u8>,
    scroll_release: Option<u8>,
}

impl X11Input {
    /// Call after obtaining explicit local authorization for this session.
    pub fn arm() -> Result<Self, String> {
        if env::var("XDG_SESSION_TYPE").as_deref() != Ok("x11")
            || env::var_os("WAYLAND_DISPLAY").is_some()
            || env::var_os("WAYLAND_SOCKET").is_some()
        {
            return Err("X11 input requires a native X11 session".into());
        }
        let display = env::var("DISPLAY").map_err(|_| "Missing local X11 display")?;
        let display = local_display(&display).ok_or("X11 input requires a local Unix display")?;
        let (connection, _) = x11rb::connect(Some(&display)).map_err(x11_error)?;
        let xwayland = connection
            .query_extension(b"XWAYLAND")
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        if xwayland.present {
            return Err("XWayland cannot provide native X11 input".into());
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
            return Err("XWayland cannot provide native X11 input".into());
        }
        let version = connection
            .xtest_get_version(2, 2)
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        if (version.major_version, version.minor_version) < (2, 2) {
            return Err("X11 input requires XTEST 2.2 or newer".into());
        }
        let xkb = connection
            .xkb_use_extension(1, 0)
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        if !xkb.supported {
            return Err("X11 input requires XKB physical key names".into());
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
            .ok_or("Missing XKB physical key names")?
            .into_iter()
            .enumerate()
        {
            let code = u8::try_from(usize::from(names.first_key) + index)
                .ok()
                .filter(|code| (setup.min_keycode..=setup.max_keycode).contains(code))
                .ok_or("Invalid XKB keycode")?;
            if key.name != [0; 4] && keys.insert(key.name, code).is_some() {
                return Err("Ambiguous XKB physical key name".into());
            }
        }
        if !keys.contains_key(b"AC01") {
            return Err("Unsupported XKB physical keyboard mapping".into());
        }
        Ok(Self {
            connection,
            keys,
            held: BTreeMap::new(),
            scroll_release: None,
        })
    }

    /// A checked request confirms X server acceptance.
    pub fn dispatch(&mut self, input: Input) -> Result<(), String> {
        match input {
            Input::Down(control) if !self.held.contains_key(&control) => {
                let code = match control {
                    Control::Key(key) => {
                        key_name(key).and_then(|name| self.keys.get(name).copied())
                    }
                    Control::Button(button) => match logical_button(button) {
                        Some(button) => self.pointer_button(button)?,
                        None => None,
                    },
                }
                .ok_or_else(|| format!("Unsupported X11 input {control:?}"))?;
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
                for (button, steps) in scroll_steps(dx, dy) {
                    if steps == 0 {
                        continue;
                    }
                    let code = self
                        .pointer_button(button)?
                        .ok_or("Missing X11 wheel button")?;
                    for _ in 0..steps {
                        self.event(BUTTON_PRESS_EVENT, code, 0, 0)?;
                        self.scroll_release = Some(code);
                        self.release_scroll()?;
                    }
                }
            }
            Input::MoveTo { .. } => return Err("Unsupported X11 input MoveTo".into()),
            Input::Down(_) => {}
        }
        Ok(())
    }

    /// Retry a wheel release that failed during dispatch, including on revocation.
    pub fn release_scroll(&mut self) -> Result<(), String> {
        if let Some(code) = self.scroll_release {
            self.event(BUTTON_RELEASE_EVENT, code, 0, 0)?;
            self.scroll_release = None;
        }
        Ok(())
    }

    pub fn has_pending_scroll(&self) -> bool {
        self.scroll_release.is_some()
    }

    fn pointer_button(&self, logical: u8) -> Result<Option<u8>, String> {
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

    fn event(&self, kind: u8, detail: u8, dx: i16, dy: i16) -> Result<(), String> {
        self.connection
            .xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, x11rb::NONE, dx, dy, 0)
            .map_err(x11_error)?
            .check()
            .map_err(x11_error)
    }
}

fn x11_error(error: impl std::fmt::Display) -> String {
    format!("X11 input: {error}")
}

fn local_display(display: &str) -> Option<String> {
    let number = display
        .strip_prefix(":")
        .or_else(|| display.strip_prefix("unix:"))
        .or_else(|| display.strip_prefix("unix/:"))?;
    let valid_number =
        |part: &str| part.bytes().all(|byte| byte.is_ascii_digit()) && part.parse::<u16>().is_ok();
    match number.split_once('.') {
        Some((display, screen)) if valid_number(display) && valid_number(screen) => {}
        None if valid_number(number) => {}
        _ => return None,
    }
    // Explicit Unix transport disables x11rb's usual localhost TCP fallback.
    Some(format!("unix/:{number}"))
}

fn logical_button(button: u16) -> Option<u8> {
    match button {
        1 => Some(1),
        2 => Some(3),
        3 => Some(2),
        _ => None,
    }
}

fn control_event(control: Control, pressed: bool) -> u8 {
    match (control, pressed) {
        (Control::Key(_), true) => KEY_PRESS_EVENT,
        (Control::Key(_), false) => KEY_RELEASE_EVENT,
        (Control::Button(_), true) => BUTTON_PRESS_EVENT,
        (Control::Button(_), false) => BUTTON_RELEASE_EVENT,
    }
}

fn motion_delta(delta: i32) -> i16 {
    delta.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

fn scroll_steps(dx: i32, dy: i32) -> [(u8, u32); 2] {
    [(dy, 4, 5), (dx, 6, 7)].map(|(delta, positive, negative)| {
        (
            if delta >= 0 { positive } else { negative },
            delta.unsigned_abs().min(MAX_SCROLL_STEPS),
        )
    })
}

// USB HID keyboard usages describe physical positions. XKB key names let
// the destination layout interpret those positions and their modifiers.
fn key_name(key: u16) -> Option<&'static [u8; 4]> {
    let indexed = |first, names: &'static [&[u8; 4]]| names[usize::from(key - first)];
    Some(match key {
        0x04..=0x1d => indexed(
            0x04,
            &[
                b"AC01", b"AB05", b"AB03", b"AC03", b"AD03", b"AC04", b"AC05", b"AC06", b"AD08",
                b"AC07", b"AC08", b"AC09", b"AB07", b"AB06", b"AD09", b"AD10", b"AD01", b"AD04",
                b"AC02", b"AD05", b"AD07", b"AB04", b"AD02", b"AB02", b"AD06", b"AB01",
            ],
        ),
        0x1e..=0x27 => indexed(
            0x1e,
            &[
                b"AE01", b"AE02", b"AE03", b"AE04", b"AE05", b"AE06", b"AE07", b"AE08", b"AE09",
                b"AE10",
            ],
        ),
        0x28..=0x31 => indexed(
            0x28,
            &[
                b"RTRN", b"ESC\0", b"BKSP", b"TAB\0", b"SPCE", b"AE11", b"AE12", b"AD11", b"AD12",
                b"BKSL",
            ],
        ),
        0x33..=0x39 => indexed(
            0x33,
            &[
                b"AC10", b"AC11", b"TLDE", b"AB08", b"AB09", b"AB10", b"CAPS",
            ],
        ),
        0x3a..=0x45 => indexed(
            0x3a,
            &[
                b"FK01", b"FK02", b"FK03", b"FK04", b"FK05", b"FK06", b"FK07", b"FK08", b"FK09",
                b"FK10", b"FK11", b"FK12",
            ],
        ),
        0x46..=0x52 => indexed(
            0x46,
            &[
                b"PRSC", b"SCLK", b"PAUS", b"INS\0", b"HOME", b"PGUP", b"DELE", b"END\0", b"PGDN",
                b"RGHT", b"LEFT", b"DOWN", b"UP\0\0",
            ],
        ),
        0x53..=0x58 => indexed(
            0x53,
            &[b"NMLK", b"KPDV", b"KPMU", b"KPSU", b"KPAD", b"KPEN"],
        ),
        0x59..=0x63 => indexed(
            0x59,
            &[
                b"KP1\0", b"KP2\0", b"KP3\0", b"KP4\0", b"KP5\0", b"KP6\0", b"KP7\0", b"KP8\0",
                b"KP9\0", b"KP0\0", b"KPDL",
            ],
        ),
        0x64 => b"LSGT",
        0x67 => b"KPEQ",
        0xe0..=0xe7 => indexed(
            0xe0,
            &[
                b"LCTL", b"LFSH", b"LALT", b"LWIN", b"RCTL", b"RTSH", b"RALT", b"RWIN",
            ],
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_only_local_displays_and_supported_controls() {
        assert_eq!(local_display(":0.1").as_deref(), Some("unix/:0.1"));
        assert_eq!(local_display("unix/:12").as_deref(), Some("unix/:12"));
        for display in ["localhost:10.0", "host:0", "tcp/:0", ":0.1.2", ":"] {
            assert_eq!(local_display(display), None);
        }
        assert_eq!(key_name(0x04), Some(b"AC01"));
        assert_eq!(key_name(0x52), Some(b"UP\0\0"));
        assert_eq!(key_name(0xe7), Some(b"RWIN"));
        assert_eq!(key_name(0xffff), None);
        assert_eq!(logical_button(2), Some(3));
        assert_eq!(logical_button(3), Some(2));
        assert_eq!(logical_button(4), None);
        assert_eq!(motion_delta(i32::MIN), i16::MIN);
        assert_eq!(motion_delta(i32::MAX), i16::MAX);
        assert_eq!(scroll_steps(2, 1), [(4, 1), (6, 2)]);
        assert_eq!(scroll_steps(i32::MIN, -2), [(5, 2), (7, MAX_SCROLL_STEPS)]);
        assert_eq!(scroll_steps(0, 0), [(4, 0), (6, 0)]);
    }
}
