//! Opt-in, listen-only source probe. This does not suppress local input and is
//! not yet suitable for remote control: local and remote apps would both see
//! events. Run on a dedicated thread after local consent, drain the bounded queue
//! promptly, and cancel the destination lease and discard queued input on every
//! return. No input is logged.

use crate::macos_input::{keycode, TAG};
use std::ffi::c_void;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{SyncSender, TrySendError},
};
use tetituts::lease::{Control, Input};

type Ref = *mut c_void;
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightListenEventAccess() -> bool;
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        mask: u64,
        callback: extern "C" fn(Ref, u32, Ref, *mut c_void) -> Ref,
        user: *mut c_void,
    ) -> Ref;
    fn CGEventGetIntegerValueField(event: Ref, field: u32) -> i64;
    fn CGEventTapEnable(tap: Ref, enable: bool);
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFRunLoopDefaultMode: *const c_void;
    fn CFMachPortCreateRunLoopSource(allocator: *const c_void, port: Ref, order: isize) -> Ref;
    fn CFRunLoopGetCurrent() -> Ref;
    fn CFRunLoopAddSource(runloop: Ref, source: Ref, mode: *const c_void);
    fn CFRunLoopRemoveSource(runloop: Ref, source: Ref, mode: *const c_void);
    fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, return_after_source: bool) -> i32;
    fn CFMachPortInvalidate(port: Ref);
    fn CFRelease(value: *const c_void);
}

#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    Cancelled,
    Escape,
    PermissionDenied,
    TapUnavailable,
    TapDisabled,
    QueueFull,
    ConsumerGone,
    UnsupportedInput,
}

pub fn can_listen() -> bool {
    unsafe { CGPreflightListenEventAccess() }
}

fn decode_key(code: i64) -> Option<u16> {
    let code = u16::try_from(code).ok()?;
    (0..=0xff).find(|&key| keycode(key) == Some(code))
}

fn supported_other_button(number: i64) -> bool {
    number == 2
}

struct State {
    sender: SyncSender<Input>,
    stop: Option<Stop>,
}

extern "C" fn callback(_: Ref, kind: u32, event: Ref, user: *mut c_void) -> Ref {
    let state = unsafe { &mut *(user as *mut State) };
    if state.stop.is_some() {
        return event;
    }
    if kind >= 0xffff_fffe {
        state.stop = Some(Stop::TapDisabled);
        return event;
    }
    if unsafe { CGEventGetIntegerValueField(event, 42) } == TAG {
        return event;
    }
    let field = |n| unsafe { CGEventGetIntegerValueField(event, n) };
    let input = match kind {
        10 | 11 => {
            let code = field(9);
            if kind == 10 && code == 53 {
                state.stop = Some(Stop::Escape);
                return event;
            }
            if kind == 10 && field(8) != 0 {
                return event;
            }
            let Some(key) = decode_key(code) else {
                state.stop = Some(Stop::UnsupportedInput);
                return event;
            };
            if kind == 10 {
                Input::Down(Control::Key(key))
            } else {
                Input::Up(Control::Key(key))
            }
        }
        // Modifier transitions need their own state machine before this probe can
        // safely be used as a remote-control source.
        12 => {
            state.stop = Some(Stop::UnsupportedInput);
            return event;
        }
        1 | 2 | 3 | 4 | 25 | 26 => {
            let button = match kind {
                1 | 2 => 1,
                3 | 4 => 2,
                _ if supported_other_button(field(3)) => 3,
                _ => {
                    state.stop = Some(Stop::UnsupportedInput);
                    return event;
                }
            };
            if matches!(kind, 1 | 3 | 25) {
                Input::Down(Control::Button(button))
            } else {
                Input::Up(Control::Button(button))
            }
        }
        27 if !supported_other_button(field(3)) => {
            state.stop = Some(Stop::UnsupportedInput);
            return event;
        }
        5 | 6 | 7 | 27 => Input::Motion {
            dx: field(4) as i32,
            dy: field(5) as i32,
        },
        22 => Input::Scroll {
            dx: field(12) as i32,
            dy: field(11) as i32,
        },
        _ => return event,
    };
    match state.sender.try_send(input) {
        Ok(()) => {}
        Err(TrySendError::Full(_)) => state.stop = Some(Stop::QueueFull),
        Err(TrySendError::Disconnected(_)) => state.stop = Some(Stop::ConsumerGone),
    }
    event
}

/// Installs a listen-only event tap on the calling thread until cancellation,
/// Escape, permission loss, an unsupported input, or queue failure. This never
/// requests OS permission. `sender` must be a bounded `sync_channel`.
pub fn capture(sender: SyncSender<Input>, cancel: &AtomicBool) -> Stop {
    if !can_listen() {
        return Stop::PermissionDenied;
    }
    let mut state = State { sender, stop: None };
    let mask = [1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 22, 25, 26, 27]
        .into_iter()
        .fold(0u64, |mask, kind| mask | (1u64 << kind));
    unsafe {
        let tap = CGEventTapCreate(
            1,
            0,
            1,
            mask,
            callback,
            &mut state as *mut State as *mut c_void,
        );
        if tap.is_null() {
            return Stop::TapUnavailable;
        }
        let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
        if source.is_null() {
            CFMachPortInvalidate(tap);
            CFRelease(tap);
            return Stop::TapUnavailable;
        }
        let runloop = CFRunLoopGetCurrent();
        CFRunLoopAddSource(runloop, source, kCFRunLoopDefaultMode);
        CGEventTapEnable(tap, true);
        while state.stop.is_none() && !cancel.load(Ordering::Acquire) && can_listen() {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.1, true);
        }
        CGEventTapEnable(tap, false);
        CFRunLoopRemoveSource(runloop, source, kCFRunLoopDefaultMode);
        CFMachPortInvalidate(tap);
        CFRelease(source);
        CFRelease(tap);
    }
    state.stop.unwrap_or_else(|| {
        if cancel.load(Ordering::Acquire) {
            Stop::Cancelled
        } else {
            Stop::PermissionDenied
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_native_codes_and_extra_buttons() {
        assert_eq!(decode_key(0), Some(0x04));
        assert_eq!(decode_key(-1), None);
        assert_eq!(decode_key(65536), None);
        assert_eq!(decode_key(65535), None);
        assert!(supported_other_button(2));
        assert!(!supported_other_button(3));
        assert!(!supported_other_button(-1));
    }
    #[test]
    fn denied_permission_never_installs_a_tap() {
        if !can_listen() {
            let (sender, _receiver) = std::sync::mpsc::sync_channel(1);
            assert_eq!(
                capture(sender, &AtomicBool::new(false)),
                Stop::PermissionDenied
            );
        }
    }
}
