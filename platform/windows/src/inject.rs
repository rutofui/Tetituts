//! Injeksi input Windows (`SendInput`) sebagai `InputSink` (K-3). Disalin dari `WinInput`
//! (`desktop/src/windows_input.rs`) dan disesuaikan dengan K-1/K-3/D-10: `MoveTo` sementara tidak
//! didukung (`Ok(())` + hitung), scroll 1/120 takik langsung, kontrol/tuts yang tidak ada di peta
//! `Ok(())` + hitung (F-5; JANGAN `Err`), `set_monitors` menyimpan daftar, `TAG` mengenali event
//! hasil injeksi sendiri (dipakai capture). Pemanggil mempersenjatai adaptor ini setelah otorisasi
//! lokal, memvalidasi tiap input terhadap lease, dan mengulang pelepasan yang gagal sebelum lease baru.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `inject::Sink::arm() -> io::Result<Sink>`
//! (impl `InputSink`; `PermissionDenied` bila desktop input tidak tersedia).
//! Pengisi: WS-70. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use crate::keymap;
use crate::scroll::{wheel_events, Axis};
use std::collections::BTreeSet;
use std::io;
use std::mem::size_of;
use std::ptr::null_mut;
use tetituts::lease::{Control, Input};
use tetituts::ports::{InputSink, SinkCaps};
use tetituts::proto::MonitorInfo;
use windows_sys::Win32::Foundation::{GetLastError, SetLastError, ERROR_ACCESS_DENIED};
use windows_sys::Win32::System::StationsAndDesktops::{
    GetThreadDesktop, GetUserObjectInformationW, UOI_IO, UOI_NAME,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT,
};

/// Penanda `dwExtraInfo` pada event hasil injeksi sendiri; capture mengenalinya lewat nilai ini.
pub const TAG: usize = 0x5465_7469;
const DEFAULT_DESKTOP: [u16; 8] = [68, 101, 102, 97, 117, 108, 116, 0];

/// Hanya memeriksa desktop. Windows tetap bisa menolak injeksi ke target tertentu (UIPI).
fn can_post() -> bool {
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

fn desktop_unavailable() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "inject: desktop input tidak tersedia",
    )
}

pub struct Sink {
    held: BTreeSet<Control>,
    monitors: Vec<MonitorInfo>,
    unsupported: u64,
}

impl Sink {
    /// Panggil hanya setelah pengguna lokal mengizinkan sesi ini.
    pub fn arm() -> io::Result<Sink> {
        if !can_post() {
            return Err(desktop_unavailable());
        }
        Ok(Sink {
            held: BTreeSet::new(),
            monitors: Vec::new(),
            unsupported: 0,
        })
    }

    /// Daftar monitor terakhir dari `set_monitors` (dipakai `MoveTo` oleh WS-70).
    pub fn monitors(&self) -> &[MonitorInfo] {
        &self.monitors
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
        if matches!(input, Input::Up(control) if !self.held.contains(&control)) {
            return Ok(());
        }
        match input {
            Input::Down(control) => {
                let Some(event) = control_event(control, false) else {
                    self.unsupported += 1;
                    return Ok(());
                };
                self.post_checked(&[event])?;
                self.held.insert(control);
            }
            Input::Up(control) => {
                // `held` memuat hanya kontrol terpetakan, jadi `control_event` selalu `Some`.
                if let Some(event) = control_event(control, true) {
                    self.post_checked(&[event])?;
                }
                self.held.remove(&control);
            }
            Input::Motion { dx, dy } => self.post_checked(&[mouse(dx, dy, 0, MOUSEEVENTF_MOVE)])?,
            Input::Scroll { dx, dy } => {
                let events = scroll_events(dx, dy);
                if !events.is_empty() {
                    self.post_checked(&events)?;
                }
            }
            // Sementara tidak didukung (WS-70 mengisi); bukan galat (F-5).
            Input::MoveTo { .. } => self.unsupported += 1,
        }
        Ok(())
    }

    fn unsupported_count(&self) -> u64 {
        self.unsupported
    }

    fn cleanup_pending(&self) -> bool {
        !self.held.is_empty()
    }

    /// Lepas semua kontrol yang masih tertahan. Gagal di tengah: sisanya tetap tertahan dan
    /// `cleanup_pending()` tetap `true` (pemanggil mengulang sebelum lease baru).
    fn finish_cleanup(&mut self) -> io::Result<()> {
        let pending: Vec<Control> = self.held.iter().copied().collect();
        for control in pending {
            if let Some(event) = control_event(control, true) {
                self.post_checked(&[event])?;
            }
            self.held.remove(&control);
        }
        Ok(())
    }
}

impl Sink {
    fn post_checked(&self, events: &[INPUT]) -> io::Result<()> {
        if !can_post() {
            return Err(desktop_unavailable());
        }
        post(events)
    }
}

/// `SendInput` sukses = event masuk ke aliran input sistem.
fn post(events: &[INPUT]) -> io::Result<()> {
    let expected = events.len() as u32;
    unsafe {
        SetLastError(0);
        let inserted = SendInput(expected, events.as_ptr(), size_of::<INPUT>() as i32);
        if inserted == expected {
            return Ok(());
        }
        // Kegagalan UIPI dapat meninggalkan kode nol.
        let code = GetLastError();
        let kind = if code == 0 || code == ERROR_ACCESS_DENIED {
            io::ErrorKind::PermissionDenied
        } else {
            io::ErrorKind::Other
        };
        Err(io::Error::new(
            kind,
            format!("inject: SendInput menyisipkan {inserted} dari {expected} (kode {code})"),
        ))
    }
}

fn scroll_events(dx: i32, dy: i32) -> Vec<INPUT> {
    wheel_events(dx, dy)
        .into_iter()
        .map(|(axis, amount)| {
            let flag = match axis {
                Axis::Vertical => MOUSEEVENTF_WHEEL,
                Axis::Horizontal => MOUSEEVENTF_HWHEEL,
            };
            mouse(0, 0, amount as u32, flag)
        })
        .collect()
}

/// `None` = kontrol tidak ada di peta (diabaikan dengan `Ok` + hitung).
fn control_event(control: Control, release: bool) -> Option<INPUT> {
    match control {
        Control::Key(usage) => {
            let (scan, extended) = keymap::split(keymap::scan_code(usage)?);
            let mut flags = KEYEVENTF_SCANCODE;
            if extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if release {
                flags |= KEYEVENTF_KEYUP;
            }
            Some(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: 0,
                        wScan: scan,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: TAG,
                    },
                },
            })
        }
        Control::Button(button) => {
            let (down, up) = match button {
                1 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
                2 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
                3 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
                _ => return None,
            };
            Some(mouse(0, 0, 0, if release { up } else { down }))
        }
    }
}

fn mouse(dx: i32, dy: i32, data: u32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: TAG,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink() -> Sink {
        Sink {
            held: BTreeSet::new(),
            monitors: Vec::new(),
            unsupported: 0,
        }
    }

    #[test]
    fn translates_extended_keys_and_skips_unowned_cleanup() {
        let event = control_event(Control::Key(0xe4), true).unwrap();
        assert_eq!(event.r#type, INPUT_KEYBOARD);
        let key = unsafe { event.Anonymous.ki };
        assert_eq!(key.wScan, 0x1d);
        assert_eq!(
            key.dwFlags,
            KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP | KEYEVENTF_SCANCODE
        );
        assert_eq!(key.dwExtraInfo, TAG);
        assert!(control_event(Control::Key(0x46), false).is_none());
        assert!(control_event(Control::Button(9), false).is_none());
        // Up tanpa Down tidak mengirim apa pun dan tidak galat
        assert!(sink().dispatch(Input::Up(Control::Key(0xe4))).is_ok());
    }

    #[test]
    fn unmapped_controls_and_moveto_are_ok_and_counted() {
        let mut s = sink();
        assert!(s.dispatch(Input::Down(Control::Key(0x46))).is_ok());
        assert!(s.dispatch(Input::Down(Control::Button(9))).is_ok());
        assert!(s
            .dispatch(Input::MoveTo {
                monitor: 0,
                x: 1,
                y: 2
            })
            .is_ok());
        assert_eq!(s.unsupported_count(), 3);
        assert!(!s.cleanup_pending());
        assert!(s.finish_cleanup().is_ok());
    }

    #[test]
    fn set_monitors_keeps_list() {
        let mut s = sink();
        let m = MonitorInfo {
            id: "A".into(),
            x: 0,
            y: 0,
            w: 10,
            h: 10,
            scale_milli: 1000,
            primary: true,
        };
        s.set_monitors(std::slice::from_ref(&m));
        assert_eq!(s.monitors(), [m]);
    }

    #[test]
    fn scroll_events_keep_direction_and_omit_zero_axes() {
        for (dx, dy, expected) in [
            (
                240,
                120,
                &[(MOUSEEVENTF_WHEEL, 120), (MOUSEEVENTF_HWHEEL, -240)][..],
            ),
            (
                -240,
                -120,
                &[(MOUSEEVENTF_WHEEL, -120), (MOUSEEVENTF_HWHEEL, 240)][..],
            ),
            (0, -120, &[(MOUSEEVENTF_WHEEL, -120)][..]),
            (120, 0, &[(MOUSEEVENTF_HWHEEL, -120)][..]),
        ] {
            let events = scroll_events(dx, dy);
            assert_eq!(events.len(), expected.len());
            for (event, &(flag, data)) in events.iter().zip(expected) {
                assert_eq!(event.r#type, INPUT_MOUSE);
                let mi = unsafe { event.Anonymous.mi };
                assert_eq!(
                    (mi.dwFlags, mi.mouseData as i32, mi.dwExtraInfo),
                    (flag, data, TAG)
                );
            }
        }
        assert!(scroll_events(0, 0).is_empty());
    }
}
