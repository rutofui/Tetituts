//! Injeksi input Windows (`SendInput`) sebagai `InputSink`. Disalin dari `WinInput`
//! (`desktop/src/windows_input.rs`) dan disesuaikan dengan K-1/K-3/D-10: `MoveTo` absolut pada
//! desktop virtual (`MOUSEEVENTF_ABSOLUTE | VIRTUALDESK`; koordinat dihitung murni oleh
//! `scroll::absolute_on_virtual_desktop` dari `set_monitors` + `monitors::physical()`; id/indeks tak
//! dikenal = `Ok(())` + hitung), scroll 1/120 takik langsung, kontrol/tuts yang tidak ada di peta
//! `Ok(())` + hitung (JANGAN `Err`), pengulangan tuts oleh `repeat::Driver`, galat
//! `SendInput`/UIPI dilaporkan sebagai `Err` dispatch, `TAG` mengenali event hasil injeksi
//! sendiri (dipakai capture). Modul ini hanya dikompilasi di Windows; terjemahan murninya diuji di
//! `keymap`/`scroll`/`repeat`. Pemanggil mempersenjatai adaptor ini setelah otorisasi
//! lokal, memvalidasi tiap input terhadap lease, dan mengulang pelepasan yang gagal sebelum lease baru.
//!
//! KONSTRUKTOR BEKU: `inject::Sink::arm() -> io::Result<Sink>`
//! (impl `InputSink`; `PermissionDenied` bila desktop input tidak tersedia).
//! Tambahan aditif: `InputSink::pointer` (posisi kursor OS di ruang logis `Captured::Pointer`).

use crate::keymap;
use crate::monitor_layout::PhysicalMonitor;
use crate::repeat::{self, Driver, RepeatTiming};
use crate::scroll::{absolute_on_virtual_desktop, wheel_events, Axis};
use std::collections::BTreeSet;
use std::io;
use std::mem::size_of;
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use tetituts::lease::{Control, Input};
use tetituts::ports::{InputSink, SinkCaps};
use tetituts::proto::MonitorInfo;
use windows_sys::Win32::Foundation::{GetLastError, SetLastError, ERROR_ACCESS_DENIED};
use windows_sys::Win32::System::StationsAndDesktops::{
    GetThreadDesktop, GetUserObjectInformationW, UOI_IO, UOI_NAME,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK,
    MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
};

/// Penanda `dwExtraInfo` pada event hasil injeksi sendiri; capture mengenalinya lewat nilai ini.
pub const TAG: usize = 0x5465_7469;
const PHYSICAL_REFRESH: Duration = Duration::from_secs(1);
const CAN_POST_CACHE: Duration = Duration::from_millis(50);

/// Hanya memeriksa desktop (case-insensitive "Default"). Windows tetap bisa menolak injeksi ke target tertentu (UIPI).
fn can_post() -> bool {
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId());
        if desktop.is_null() {
            return false;
        }
        let mut name = [0_u16; 32];
        let mut is_input = 0_i32;
        if GetUserObjectInformationW(
            desktop,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            size_of::<[u16; 32]>() as u32,
            null_mut(),
        ) == 0
        {
            return false;
        }
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        if !String::from_utf16_lossy(&name[..end]).eq_ignore_ascii_case("Default") {
            return false;
        }
        GetUserObjectInformationW(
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
        "Input injection: the input desktop is unavailable",
    )
}

pub struct Sink {
    held: BTreeSet<Control>,
    monitors: Vec<MonitorInfo>,
    /// Cache `monitors::physical()`; disegarkan berkala dan saat id tak ketemu.
    physical: Vec<PhysicalMonitor>,
    physical_at: Option<Instant>,
    can_post_ok_at: Option<Instant>,
    unsupported: u64,
    repeat_timing: RepeatTiming,
    driver: Option<Driver>,
}

impl Sink {
    /// Panggil hanya setelah pengguna lokal mengizinkan sesi ini.
    pub fn arm() -> io::Result<Sink> {
        if !can_post() {
            return Err(desktop_unavailable());
        }
        Ok(Sink::unarmed())
    }

    fn unarmed() -> Sink {
        Sink {
            held: BTreeSet::new(),
            monitors: Vec::new(),
            physical: Vec::new(),
            physical_at: None,
            can_post_ok_at: None,
            unsupported: 0,
            repeat_timing: repeat::system_timing().unwrap_or_default(),
            driver: None,
        }
    }

    /// Utas pengulang dibuat malas saat tuts non-modifier pertama ditekan.
    fn driver(&mut self) -> Option<&Driver> {
        if self.driver.is_none() {
            self.driver = Driver::spawn(self.repeat_timing, |usage| {
                if !can_post() {
                    return Err(desktop_unavailable());
                }
                let event = control_event(Control::Key(usage), false)
                    .ok_or_else(|| io::Error::other("Unmapped key repeat"))?;
                post(&[event])
            })
            .ok();
        }
        self.driver.as_ref()
    }

    /// Koordinat absolut untuk `MoveTo`; segarkan cache fisik bila basi (> 1 detik) atau id tak ketemu.
    fn resolve_absolute(&mut self, id: &str, x: u16, y: u16) -> Option<(i32, i32)> {
        let now = Instant::now();
        let stale = self
            .physical_at
            .is_none_or(|t| now.saturating_duration_since(t) >= PHYSICAL_REFRESH);
        if !stale {
            if let Some(at) = absolute_on_virtual_desktop(&self.physical, id, x, y) {
                return Some(at);
            }
        }
        if let Ok(phys) = crate::monitors::physical() {
            self.physical = phys;
            self.physical_at = Some(now);
        }
        absolute_on_virtual_desktop(&self.physical, id, x, y)
    }

    /// Daftar monitor terakhir dari `set_monitors` (indeks `MoveTo.monitor` merujuk daftar ini).
    pub fn monitors(&self) -> &[MonitorInfo] {
        &self.monitors
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        let _ = self.finish_cleanup();
    }
}

impl InputSink for Sink {
    fn shared_drag(&self) -> Option<&tetituts::ports::SharedDragSource> {
        Some(&crate::edge_drop::SHARED)
    }

    fn caps(&self) -> SinkCaps {
        SinkCaps {
            pointer_absolute: true,
            keyboard: true,
            buttons: true,
            scroll: true,
        }
    }

    fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
        self.monitors = monitors.to_vec();
        if let Ok(phys) = crate::monitors::physical() {
            self.physical = phys;
            self.physical_at = Some(Instant::now());
        }
    }

    fn dispatch(&mut self, input: Input) -> io::Result<()> {
        let driver_err = self.driver.as_ref().and_then(Driver::take_failure);
        if let Input::Up(control) = input {
            // Lepas tuts/tombol meski ulangan melaporkan galat agar tidak ada yang tersangkut.
            if self.held.contains(&control) {
                if let (Control::Key(usage), Some(d)) = (control, &self.driver) {
                    d.release(usage);
                }
                self.release_held(control)?;
            }
            return driver_err.map_or(Ok(()), Err);
        }
        if let Some(e) = driver_err {
            return Err(e);
        }
        match input {
            Input::Down(control) => {
                if self.held.contains(&control) {
                    return Ok(());
                }
                let Some(event) = control_event(control, false) else {
                    self.unsupported += 1;
                    return Ok(());
                };
                self.post_checked(&[event])?;
                self.held.insert(control);
                if let Control::Key(usage) = control {
                    if keymap::repeats(usage) {
                        if let Some(d) = self.driver() {
                            d.press(usage);
                        }
                    }
                }
            }
            Input::Up(_) => unreachable!(),
            Input::Motion { dx, dy } => self.post_checked(&[mouse(dx, dy, 0, MOUSEEVENTF_MOVE)])?,
            Input::Scroll { dx, dy } => {
                let events = scroll_events(dx, dy);
                if !events.is_empty() {
                    self.post_checked(&events)?;
                }
            }
            // `monitor` = indeks ke daftar `set_monitors`; indeks/id tak dikenal bukan galat.
            Input::MoveTo { monitor, x, y } => {
                let id = self
                    .monitors
                    .get(usize::from(monitor))
                    .map(|m| m.id.clone());
                match id.and_then(|id| self.resolve_absolute(&id, x, y)) {
                    Some((ax, ay)) => self.post_checked(&[mouse(
                        ax,
                        ay,
                        0,
                        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    )])?,
                    None => self.unsupported += 1,
                }
            }
        }
        Ok(())
    }

    fn unsupported_count(&self) -> u64 {
        self.unsupported
    }

    /// Ruang yang sama dengan `Captured::Pointer` (`Core::mouse`): piksel fisik -> logis lewat
    /// `monitor_layout::arrange`. `SendInput` sudah menggerakkan kursor sebelum kembali.
    fn pointer(&self) -> Option<(i32, i32)> {
        // Cache fisik (`set_monitors`/`MoveTo`) menghindari enumerasi monitor tiap gerak.
        if self.physical.is_empty() {
            let (x, y) = crate::cursor::position().ok()?;
            return Some((x.round() as i32, y.round() as i32));
        }
        let (px, py) = crate::cursor::position_physical().ok()?;
        crate::monitor_layout::to_logical(&self.physical, px, py)
    }

    fn cleanup_pending(&self) -> bool {
        !self.held.is_empty()
    }

    /// Lepas semua kontrol yang masih tertahan; coba lepas SEMUANYA meski ada yang gagal agar
    /// tidak ada kontrol tersisa tertahan, lalu kembalikan galat pertama bila ada.
    fn finish_cleanup(&mut self) -> io::Result<()> {
        if let Some(d) = &self.driver {
            d.cancel_all();
            let _ = d.take_failure();
        }
        let pending: Vec<Control> = self.held.iter().copied().collect();
        let mut first_err = None;
        for control in pending {
            if let Err(e) = self.release_held(control) {
                first_err.get_or_insert(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    }
}

impl Sink {
    fn release_held(&mut self, control: Control) -> io::Result<()> {
        if let Some(event) = control_event(control, true) {
            self.post_checked(&[event])?;
        }
        self.held.remove(&control);
        Ok(())
    }

    fn post_checked(&mut self, events: &[INPUT]) -> io::Result<()> {
        let now = Instant::now();
        let fresh = self
            .can_post_ok_at
            .is_some_and(|t| now.saturating_duration_since(t) < CAN_POST_CACHE);
        if !fresh {
            if !can_post() {
                return Err(desktop_unavailable());
            }
            self.can_post_ok_at = Some(now);
        }
        let r = post(events);
        if r.is_err() {
            self.can_post_ok_at = None;
        }
        r
    }
}

/// `SendInput` sukses = event masuk ke aliran input sistem.
fn post(events: &[INPUT]) -> io::Result<()> {
    let expected = events.len() as u32;
    unsafe {
        let prev_dpi = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        SetLastError(0);
        let inserted = SendInput(expected, events.as_ptr(), size_of::<INPUT>() as i32);
        let code = GetLastError();
        if !prev_dpi.is_null() {
            SetThreadDpiAwarenessContext(prev_dpi);
        }
        if inserted == expected {
            return Ok(());
        }
        // Kegagalan UIPI dapat meninggalkan kode nol.
        let kind = if code == 0 || code == ERROR_ACCESS_DENIED {
            io::ErrorKind::PermissionDenied
        } else {
            io::ErrorKind::Other
        };
        Err(io::Error::new(
            kind,
            format!(
                "Input injection: SendInput inserted {inserted} of {expected} events (code {code})"
            ),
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
            // WM_MOUSEWHEEL exposes a signed 16-bit delta. Never wrap the
            // direction when several high-resolution events are combined.
            let delta = amount.clamp(i32::from(i16::MIN), i32::from(i16::MAX));
            mouse(0, 0, delta as u32, flag)
        })
        .collect()
}

/// `None` = kontrol tidak ada di peta (diabaikan dengan `Ok` + hitung).
fn control_event(control: Control, release: bool) -> Option<INPUT> {
    match control {
        Control::Key(usage) => {
            let (vk, scan, mut flags) = if let Some(vk) = keymap::virtual_key(usage) {
                (vk, 0, 0)
            } else {
                let (scan, extended) = keymap::split(keymap::scan_code(usage)?);
                let flags = KEYEVENTF_SCANCODE | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
                (0, scan, flags)
            };
            if release {
                flags |= KEYEVENTF_KEYUP;
            }
            Some(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: scan,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: TAG,
                    },
                },
            })
        }
        Control::Button(button) => {
            let (down, up, data) = match button {
                1 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
                2 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
                3 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
                4 | 5 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, u32::from(button - 3)),
                _ => return None,
            };
            Some(mouse(0, 0, data, if release { up } else { down }))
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
        Sink::unarmed()
    }

    #[test]
    fn extended_layout_pause_uses_the_virtual_key_not_a_num_lock_scan() {
        for release in [false, true] {
            let key = control_event(Control::Key(0x48), release).unwrap();
            let k = unsafe { key.Anonymous.ki };
            assert_eq!((k.wVk, k.wScan), (0x13, 0));
            assert_eq!(k.dwFlags, if release { KEYEVENTF_KEYUP } else { 0 });
            assert_eq!(k.dwExtraInfo, TAG);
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
        let snapshot = control_event(Control::Key(0x46), true).unwrap();
        let snapshot = unsafe { snapshot.Anonymous.ki };
        assert_eq!(snapshot.wVk, 0x2c);
        assert_eq!(snapshot.dwFlags, KEYEVENTF_KEYUP);
        let xbutton = control_event(Control::Button(4), false).unwrap();
        let xbutton = unsafe { xbutton.Anonymous.mi };
        assert_eq!(xbutton.dwFlags, MOUSEEVENTF_XDOWN);
        assert_eq!(xbutton.mouseData, 1);
        assert!(control_event(Control::Button(9), false).is_none());
        // Up tanpa Down tidak mengirim apa pun dan tidak galat
        assert!(sink().dispatch(Input::Up(Control::Key(0xe4))).is_ok());
    }

    #[test]
    fn unmapped_controls_and_moveto_are_ok_and_counted() {
        let mut s = sink();
        assert!(s.dispatch(Input::Down(Control::Key(0xffff))).is_ok());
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
            (
                i32::MIN,
                i32::MIN,
                &[(MOUSEEVENTF_WHEEL, -32768), (MOUSEEVENTF_HWHEEL, 32767)][..],
            ),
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
