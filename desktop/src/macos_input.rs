//! Destination-side Quartz posting. `arm` is an explicit local authorization
//! boundary; the caller must validate the lease before every dispatch, cancel it
//! before cleanup, and retain failed releases until they can be retried.
//! Quartz posting is asynchronous and cannot confirm delivery to an application.
//! Back-to-back motion reads the current Quartz position; since posting is
//! asynchronous, consecutive deltas can be lost. This path is not yet validated
//! for remote pointer control; display clamping and reconciliation are needed.

use std::collections::BTreeSet;
use std::ffi::c_void;
use tetituts::lease::{Control, Input};

pub(crate) const TAG: i64 = 0x5465_7469_7475_7473;
type Event = *mut c_void;
#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightPostEventAccess() -> bool;
    fn CGEventCreate(source: *const c_void) -> Event;
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> Event;
    fn CGEventCreateMouseEvent(
        source: *const c_void,
        kind: u32,
        point: Point,
        button: u32,
    ) -> Event;
    fn CGEventCreateScrollWheelEvent(source: *const c_void, units: u32, count: u32, ...) -> Event;
    fn CGEventGetLocation(event: Event) -> Point;
    fn CGEventSetIntegerValueField(event: Event, field: u32, value: i64);
    fn CGEventSetFlags(event: Event, flags: u64);
    fn CGEventPost(tap: u32, event: Event);
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(value: *const c_void);
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    PermissionDenied,
    UnsupportedControl(Control),
    /// The input kind is not implemented by this adapter (e.g. `Input::MoveTo`).
    UnsupportedInput,
    EventCreationFailed,
}

/// Returns the current posting permission without requesting or prompting for it.
pub fn can_post() -> bool {
    unsafe { CGPreflightPostEventAccess() }
}

pub struct MacInput {
    held: BTreeSet<Control>,
}
impl MacInput {
    /// Call only after the local user has authorized this particular session.
    pub fn arm() -> Result<Self, Error> {
        if !can_post() {
            return Err(Error::PermissionDenied);
        }
        Ok(Self {
            held: BTreeSet::new(),
        })
    }

    /// Posting success means Quartz accepted the event, not that a target received it.
    pub fn dispatch(&mut self, input: Input) -> Result<(), Error> {
        // The receiver records a down before dispatch. A failed down must not
        // cause a synthetic up for a physical control this adapter never owned.
        if let Input::Up(control) = input {
            if !self.held.contains(&control) {
                return Ok(());
            }
        }
        if !can_post() {
            return Err(Error::PermissionDenied);
        }
        let mut next = self.held.clone();
        match input {
            Input::Down(c) => {
                next.insert(c);
            }
            Input::Up(c) => {
                next.remove(&c);
            }
            _ => {}
        }
        let event = unsafe {
            match input {
                Input::Down(Control::Key(key)) | Input::Up(Control::Key(key)) => {
                    let code = keycode(key).ok_or(Error::UnsupportedControl(Control::Key(key)))?;
                    CGEventCreateKeyboardEvent(
                        std::ptr::null(),
                        code,
                        matches!(input, Input::Down(_)),
                    )
                }
                Input::Down(Control::Button(button)) | Input::Up(Control::Button(button)) => {
                    let (button, down_kind, up_kind) = mouse_button(button)?;
                    let p = location()?;
                    CGEventCreateMouseEvent(
                        std::ptr::null(),
                        if matches!(input, Input::Down(_)) {
                            down_kind
                        } else {
                            up_kind
                        },
                        p,
                        button,
                    )
                }
                Input::Motion { dx, dy } => {
                    let mut p = location()?;
                    p.x += f64::from(dx);
                    p.y += f64::from(dy);
                    let (kind, button) = if next.contains(&Control::Button(1)) {
                        (6, 0)
                    } else if next.contains(&Control::Button(2)) {
                        (7, 1)
                    } else if next.contains(&Control::Button(3)) {
                        (27, 2)
                    } else {
                        (5, 0)
                    };
                    CGEventCreateMouseEvent(std::ptr::null(), kind, p, button)
                }
                Input::Scroll { dx, dy } => {
                    CGEventCreateScrollWheelEvent(std::ptr::null(), 0, 2, dy, dx)
                }
                Input::MoveTo { .. } => return Err(Error::UnsupportedInput),
            }
        };
        if event.is_null() {
            return Err(Error::EventCreationFailed);
        }
        unsafe {
            CGEventSetIntegerValueField(event, 42, TAG);
            CGEventSetFlags(event, modifier_flags(&next));
            CGEventPost(0, event);
            CFRelease(event);
        }
        self.held = next;
        Ok(())
    }
}

unsafe fn location() -> Result<Point, Error> {
    let event = CGEventCreate(std::ptr::null());
    if event.is_null() {
        return Err(Error::EventCreationFailed);
    }
    let point = CGEventGetLocation(event);
    CFRelease(event);
    Ok(point)
}

fn mouse_button(button: u16) -> Result<(u32, u32, u32), Error> {
    match button {
        1 => Ok((0, 1, 2)),
        2 => Ok((1, 3, 4)),
        3 => Ok((2, 25, 26)),
        _ => Err(Error::UnsupportedControl(Control::Button(button))),
    }
}

fn modifier_flags(held: &BTreeSet<Control>) -> u64 {
    [
        (0xe0, 1 << 18),
        (0xe1, 1 << 17),
        (0xe2, 1 << 19),
        (0xe3, 1 << 20),
        (0xe4, 1 << 18),
        (0xe5, 1 << 17),
        (0xe6, 1 << 19),
        (0xe7, 1 << 20),
    ]
    .into_iter()
    .filter(|(key, _)| held.contains(&Control::Key(*key)))
    .fold(0, |flags, (_, flag)| flags | flag)
}

// USB HID keyboard page usages mapped to macOS virtual keycodes, independent of layout.
pub(crate) fn keycode(key: u16) -> Option<u16> {
    Some(match key {
        0x04..=0x1d => [
            0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7,
            16, 6,
        ][(key - 4) as usize],
        0x1e..=0x27 => [18, 19, 20, 21, 23, 22, 26, 28, 25, 29][(key - 0x1e) as usize],
        0x28 => 36,
        0x29 => 53,
        0x2a => 51,
        0x2b => 48,
        0x2c => 49,
        0x2d => 27,
        0x2e => 24,
        0x2f => 33,
        0x30 => 30,
        0x31 => 42,
        0x33 => 41,
        0x34 => 39,
        0x35 => 50,
        0x36 => 43,
        0x37 => 47,
        0x38 => 44,
        0x39 => 57,
        0x3a..=0x45 => {
            [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111][(key - 0x3a) as usize]
        }
        0x49 => 114,
        0x4a => 115,
        0x4b => 116,
        0x4c => 117,
        0x4d => 119,
        0x4e => 121,
        0x4f => 124,
        0x50 => 123,
        0x51 => 125,
        0x52 => 126,
        0x54 => 75,
        0x55 => 67,
        0x56 => 78,
        0x57 => 69,
        0x58 => 76,
        0x59..=0x61 => [83, 84, 85, 86, 87, 88, 89, 91, 92][(key - 0x59) as usize],
        0x62 => 82,
        0x63 => 65,
        0x67 => 81,
        0xe0..=0xe7 => [59, 56, 58, 55, 62, 60, 61, 54][(key - 0xe0) as usize],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translation_and_permission_are_fail_closed() {
        assert_eq!(keycode(0x04), Some(0));
        assert_eq!(keycode(0xe7), Some(54));
        assert_eq!(keycode(0xffff), None);
        assert_eq!(
            mouse_button(4),
            Err(Error::UnsupportedControl(Control::Button(4)))
        );
        assert_eq!(
            modifier_flags(&BTreeSet::from([Control::Key(0xe1)])),
            1 << 17
        );
        if !can_post() {
            assert!(matches!(MacInput::arm(), Err(Error::PermissionDenied)));
            let mut sink = MacInput {
                held: BTreeSet::new(),
            };
            assert_eq!(sink.dispatch(Input::Up(Control::Key(0xffff))), Ok(()));
            assert_eq!(sink.dispatch(Input::Up(Control::Button(4))), Ok(()));
            assert_eq!(
                sink.dispatch(Input::Down(Control::Key(0xffff))),
                Err(Error::PermissionDenied)
            );
        }
    }
}
