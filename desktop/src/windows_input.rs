//! The caller arms this adapter after local authorization, validates each input
//! against the lease, and retries failed releases before granting another lease.

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::null_mut;
use tetituts::lease::{Control, Input};

pub(crate) const TAG: usize = 0x5465_7469;
const INPUT_MOUSE: u32 = 0;
const INPUT_KEYBOARD: u32 = 1;
const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
const KEYEVENTF_KEYUP: u32 = 0x0002;
const KEYEVENTF_SCANCODE: u32 = 0x0008;
const MOUSEEVENTF_MOVE: u32 = 0x0001;
const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
const MOUSEEVENTF_WHEEL: u32 = 0x0800;
const MOUSEEVENTF_HWHEEL: u32 = 0x1000;
const WHEEL_DELTA: i32 = 120;
const UOI_NAME: i32 = 2;
const UOI_IO: i32 = 6;
const DEFAULT_DESKTOP: [u16; 8] = [68, 101, 102, 97, 117, 108, 116, 0];

#[repr(C)]
struct RawInput {
    kind: u32,
    payload: Payload,
}

#[repr(C)]
union Payload {
    mouse: MouseInput,
    key: KeyInput,
}

// The omitted HARDWAREINPUT variant is smaller than both variants below.
#[repr(C)]
#[derive(Clone, Copy)]
struct MouseInput {
    dx: i32,
    dy: i32,
    data: u32,
    flags: u32,
    time: u32,
    tag: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct KeyInput {
    vk: u16,
    scan: u16,
    flags: u32,
    time: u32,
    tag: usize,
}

const _: () = assert!(size_of::<RawInput>() == if size_of::<usize>() == 8 { 40 } else { 28 });

#[link(name = "user32")]
extern "system" {
    fn SendInput(count: u32, inputs: *const RawInput, size: i32) -> u32;
    fn GetThreadDesktop(thread: u32) -> *mut c_void;
    fn GetUserObjectInformationW(
        object: *mut c_void,
        index: i32,
        info: *mut c_void,
        length: u32,
        needed: *mut u32,
    ) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn GetLastError() -> u32;
    fn SetLastError(code: u32);
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    DesktopUnavailable,
    UnsupportedControl(Control),
    /// The input kind is not implemented by this adapter (e.g. `Input::MoveTo`).
    UnsupportedInput,
    SendFailed {
        inserted: u32,
        expected: u32,
        code: u32,
    },
}

/// Checks the desktop only. Windows can reject injection to a particular target
/// even when the desktop is available.
pub fn can_post() -> bool {
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId());
        if desktop.is_null() {
            return false;
        }
        let mut name = [0_u16; DEFAULT_DESKTOP.len()];
        let mut is_input = 0_i32;
        GetUserObjectInformationW(
            desktop,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            size_of::<[u16; DEFAULT_DESKTOP.len()]>() as u32,
            null_mut(),
        ) != 0
            && name == DEFAULT_DESKTOP
            && GetUserObjectInformationW(
                desktop,
                UOI_IO,
                (&mut is_input as *mut i32).cast(),
                size_of::<i32>() as u32,
                null_mut(),
            ) != 0
            && is_input != 0
    }
}

pub struct WinInput {
    held: BTreeSet<Control>,
}

impl WinInput {
    /// Call only after the local user has authorized this particular session.
    pub fn arm() -> Result<Self, Error> {
        if !can_post() {
            return Err(Error::DesktopUnavailable);
        }
        Ok(Self {
            held: BTreeSet::new(),
        })
    }

    /// A successful SendInput call confirms insertion into the system input stream.
    pub fn dispatch(&mut self, input: Input) -> Result<(), Error> {
        if matches!(input, Input::Up(control) if !self.held.contains(&control)) {
            return Ok(());
        }
        if !can_post() {
            return Err(Error::DesktopUnavailable);
        }
        match input {
            Input::Down(control) => {
                post(&[control_event(control, false)?])?;
                self.held.insert(control);
            }
            Input::Up(control) => {
                post(&[control_event(control, true)?])?;
                self.held.remove(&control);
            }
            Input::Motion { dx, dy } => post(&[mouse(dx, dy, 0, MOUSEEVENTF_MOVE)])?,
            Input::Scroll { dx, dy } => scroll(dx, dy, post)?,
            Input::MoveTo { .. } => return Err(Error::UnsupportedInput),
        }
        Ok(())
    }
}

fn scroll(
    dx: i32,
    dy: i32,
    send: impl FnOnce(&[RawInput]) -> Result<(), Error>,
) -> Result<(), Error> {
    // The protocol uses Quartz signs: positive means up or left.
    let events = [
        mouse(
            0,
            0,
            dy.saturating_mul(WHEEL_DELTA) as u32,
            MOUSEEVENTF_WHEEL,
        ),
        mouse(
            0,
            0,
            dx.saturating_mul(-WHEEL_DELTA) as u32,
            MOUSEEVENTF_HWHEEL,
        ),
    ];
    match (dx, dy) {
        (0, 0) => Ok(()),
        (0, _) => send(&events[..1]),
        (_, 0) => send(&events[1..]),
        _ => send(&events),
    }
}

fn post(events: &[RawInput]) -> Result<(), Error> {
    let expected = events.len() as u32;
    unsafe {
        SetLastError(0);
        let inserted = SendInput(expected, events.as_ptr(), size_of::<RawInput>() as i32);
        if inserted == expected {
            Ok(())
        } else {
            // UIPI failures may leave the code at zero.
            Err(Error::SendFailed {
                inserted,
                expected,
                code: GetLastError(),
            })
        }
    }
}

fn control_event(control: Control, release: bool) -> Result<RawInput, Error> {
    match control {
        Control::Key(usage) => {
            let scan = scan_code(usage).ok_or(Error::UnsupportedControl(control))?;
            let mut flags = KEYEVENTF_SCANCODE;
            if scan >> 8 == 0xe0 {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if release {
                flags |= KEYEVENTF_KEYUP;
            }
            Ok(RawInput {
                kind: INPUT_KEYBOARD,
                payload: Payload {
                    key: KeyInput {
                        vk: 0,
                        scan: scan & 0xff,
                        flags,
                        time: 0,
                        tag: TAG,
                    },
                },
            })
        }
        Control::Button(button) => {
            let (down, up) = match button {
                1 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
                2 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
                3 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
                _ => return Err(Error::UnsupportedControl(control)),
            };
            Ok(mouse(0, 0, 0, if release { up } else { down }))
        }
    }
}

fn mouse(dx: i32, dy: i32, data: u32, flags: u32) -> RawInput {
    RawInput {
        kind: INPUT_MOUSE,
        payload: Payload {
            mouse: MouseInput {
                dx,
                dy,
                data,
                flags,
                time: 0,
                tag: TAG,
            },
        },
    }
}

// USB HID keyboard usage page to set 1 make codes. See the scan code table at
// https://learn.microsoft.com/en-us/windows/win32/inputdev/about-keyboard-input#scan-codes
fn scan_code(usage: u16) -> Option<u16> {
    Some(match usage {
        0x04..=0x1d => [
            0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31,
            0x18, 0x19, 0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
        ][usize::from(usage - 0x04)],
        0x1e..=0x27 => usage - 0x1c,
        0x28..=0x31 => {
            [0x1c, 0x01, 0x0e, 0x0f, 0x39, 0x0c, 0x0d, 0x1a, 0x1b, 0x2b][usize::from(usage - 0x28)]
        }
        // 0x32 aliases 0x31 on Windows. Accept only one owner for scan code 0x2b.
        0x33..=0x39 => [0x27, 0x28, 0x29, 0x33, 0x34, 0x35, 0x3a][usize::from(usage - 0x33)],
        0x3a..=0x43 => usage + 1,
        0x44..=0x45 => usage + 0x13,
        // Print Screen has special sequences whose injection is unverified.
        0x47 => 0x46,
        // Pause uses an E1 sequence, which KEYEVENTF_EXTENDEDKEY cannot encode.
        0x49..=0x52 => [
            0xe052, 0xe047, 0xe049, 0xe053, 0xe04f, 0xe051, 0xe04d, 0xe04b, 0xe050, 0xe048,
        ][usize::from(usage - 0x49)],
        0x53..=0x65 => [
            0x45, 0xe035, 0x37, 0x4a, 0x4e, 0xe01c, 0x4f, 0x50, 0x51, 0x4b, 0x4c, 0x4d, 0x47, 0x48,
            0x49, 0x52, 0x53, 0x56, 0xe05d,
        ][usize::from(usage - 0x53)],
        0x67 => 0x59,
        0xe0..=0xe7 => {
            [0x1d, 0x2a, 0x38, 0xe05b, 0xe01d, 0x36, 0xe038, 0xe05c][usize::from(usage - 0xe0)]
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_extended_keys_and_skips_unowned_cleanup() {
        let event = control_event(Control::Key(0xe4), true).unwrap();
        assert_eq!(event.kind, INPUT_KEYBOARD);
        let key = unsafe { event.payload.key };
        assert_eq!(key.scan, 0x1d);
        assert_eq!(
            key.flags,
            KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP | KEYEVENTF_SCANCODE
        );
        assert_eq!(key.tag, TAG);
        assert!(matches!(
            control_event(Control::Key(0x46), false),
            Err(Error::UnsupportedControl(Control::Key(0x46)))
        ));
        let mut seen = BTreeSet::new();
        assert!((0..=0xff)
            .filter_map(scan_code)
            .all(|scan| seen.insert(scan)));
        let mut adapter = WinInput {
            held: BTreeSet::new(),
        };
        assert_eq!(adapter.dispatch(Input::Up(Control::Key(0xe4))), Ok(()));
    }

    #[test]
    fn scroll_keeps_direction_and_omits_zero_axes() {
        for (dx, dy, expected) in [
            (
                2,
                1,
                &[(MOUSEEVENTF_WHEEL, 120), (MOUSEEVENTF_HWHEEL, -240)][..],
            ),
            (
                -2,
                -1,
                &[(MOUSEEVENTF_WHEEL, -120), (MOUSEEVENTF_HWHEEL, 240)][..],
            ),
            (0, -1, &[(MOUSEEVENTF_WHEEL, -120)][..]),
            (1, 0, &[(MOUSEEVENTF_HWHEEL, -120)][..]),
        ] {
            let mut sent = false;
            scroll(dx, dy, |events| {
                sent = true;
                assert_eq!(events.len(), expected.len());
                for (event, &(flag, data)) in events.iter().zip(expected) {
                    assert_eq!(event.kind, INPUT_MOUSE);
                    let mouse = unsafe { event.payload.mouse };
                    assert_eq!(
                        (mouse.flags, mouse.data as i32, mouse.tag),
                        (flag, data, TAG)
                    );
                }
                Ok(())
            })
            .unwrap();
            assert!(sent);
        }
        assert_eq!(scroll(0, 0, |_| panic!("empty scroll was posted")), Ok(()));
    }
}
