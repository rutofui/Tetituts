use std::io;
use std::ptr::{from_mut, null, null_mut};
use std::thread;
use std::time::{Duration, Instant};

use crate::focus_keys::FocusKeys;
use windows_sys::core::{w, BOOL};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, GetSysColorBrush, MonitorFromWindow, COLOR_WINDOW, HDC,
    HMONITOR, MONITORINFOEXW, MONITOR_DEFAULTTONULL,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    AreDpiAwarenessContextsEqual, GetDpiForWindow, GetThreadDpiAwarenessContext,
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, VK_ESCAPE, VK_F8};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    IsWindow, LoadCursorW, PeekMessageW, RegisterClassW, ShowWindow, CW_USEDEFAULT, IDC_ARROW,
    MONITORINFOF_PRIMARY, MSG, PM_REMOVE, SW_SHOWNOACTIVATE, WM_CLOSE, WM_KEYDOWN, WM_KEYUP,
    WM_KILLFOCUS, WM_NCLBUTTONDOWN, WM_NCRBUTTONDOWN, WM_QUIT, WM_SYSCOMMAND, WM_SYSKEYUP,
    WNDCLASSW, WS_CAPTION, WS_POPUP,
};

const WINDOW_CLASS: windows_sys::core::PCWSTR = w!("TetitutsWindowsProbe");
thread_local! {
    static FOCUS_KEYS: FocusKeys = FocusKeys::default();
}

pub fn run(focus_test: bool) -> Result<(), String> {
    // All probe windows and display queries use this thread until the process exits.
    let previous =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if previous.is_null() {
        return Err("SetThreadDpiAwarenessContext rejected Per-Monitor V2".into());
    }
    if unsafe {
        AreDpiAwarenessContextsEqual(
            GetThreadDpiAwarenessContext(),
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    } == 0
    {
        return Err("Expected Per-Monitor V2 DPI awareness".into());
    }

    let instance = register_window_class()?;
    let mut monitors = Vec::<HMONITOR>::new();
    // The enumeration is synchronous and the callback borrows this vector only during the call.
    let enumerated = unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect_monitor),
            (&mut monitors as *mut Vec<HMONITOR>) as LPARAM,
        )
    };
    if enumerated == 0 || monitors.is_empty() {
        return Err("EnumDisplayMonitors did not return a desktop monitor".into());
    }

    println!("dpi_awareness=per-monitor-v2");
    for monitor in monitors {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(monitor, from_mut(&mut info).cast()) } == 0 {
            return Err("GetMonitorInfoW failed".into());
        }

        let device = String::from_utf16_lossy(
            info.szDevice
                .split(|&unit| unit == 0)
                .next()
                .unwrap_or_default(),
        );
        let rect = info.monitorInfo.rcMonitor;
        let dpi =
            monitor_dpi(instance, monitor, rect).map_err(|error| format!("{device}: {error}"))?;
        let primary = info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0;
        println!(
            "device={device} primary={primary} rect=({},{})..({},{}) dpi={dpi}",
            rect.left, rect.top, rect.right, rect.bottom
        );
    }

    if focus_test {
        check_focused_window(instance)?;
    }
    Ok(())
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    data: LPARAM,
) -> BOOL {
    let monitors = unsafe { &mut *(data as *mut Vec<HMONITOR>) };
    monitors.push(monitor);
    1
}

fn monitor_dpi(instance: HINSTANCE, monitor: HMONITOR, rect: RECT) -> Result<u32, String> {
    // Sample DPI with a hidden window at the monitor's center in virtual screen pixels.
    let x = rect.left.midpoint(rect.right);
    let y = rect.top.midpoint(rect.bottom);
    let window = unsafe {
        CreateWindowExW(
            0,
            WINDOW_CLASS,
            null(),
            WS_POPUP,
            x,
            y,
            1,
            1,
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    };
    if window.is_null() {
        return Err(last_error("CreateWindowExW"));
    }

    let actual_monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONULL) };
    let dpi = unsafe { GetDpiForWindow(window) };
    if unsafe { DestroyWindow(window) } == 0 {
        return Err(last_error("DestroyWindow"));
    }
    if actual_monitor != monitor {
        return Err("The probe window landed on a different monitor".into());
    }
    if dpi == 0 {
        return Err("GetDpiForWindow returned zero".into());
    }
    Ok(dpi)
}

fn last_error(api: &str) -> String {
    format!("{api}: {}", io::Error::last_os_error())
}

fn register_window_class() -> Result<HINSTANCE, String> {
    let instance = unsafe { GetModuleHandleW(null()) };
    if instance.is_null() {
        return Err(last_error("GetModuleHandleW"));
    }
    let class = WNDCLASSW {
        hInstance: instance,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
        lpszClassName: WINDOW_CLASS,
        lpfnWndProc: Some(window_proc),
        ..WNDCLASSW::default()
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(last_error("RegisterClassW"));
    }
    Ok(instance)
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_KILLFOCUS {
        FOCUS_KEYS.with(FocusKeys::reset);
    }
    // Avoid a modal move or menu loop inside the bounded focus test.
    match message {
        WM_NCLBUTTONDOWN | WM_NCRBUTTONDOWN | WM_SYSCOMMAND => 0,
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

fn check_focused_window(instance: HINSTANCE) -> Result<(), String> {
    let window = unsafe {
        CreateWindowExW(
            0,
            WINDOW_CLASS,
            w!("Tetituts probe | Press and release F8 or press Esc"),
            WS_CAPTION,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            460,
            140,
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    };
    if window.is_null() {
        return Err(last_error("CreateWindowExW (focus test)"));
    }
    println!("Click inside the probe window, then press and release F8 within 30 seconds. Escape cancels.");
    unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut outcome = Err("focus_test=timeout");
    while Instant::now() < deadline && unsafe { IsWindow(window) } != 0 {
        let mut message = MSG::default();
        if unsafe { PeekMessageW(&mut message, window, 0, 0, PM_REMOVE) } == 0 {
            thread::sleep(Duration::from_millis(20));
            continue;
        }
        match message.message {
            WM_CLOSE | WM_QUIT => {
                outcome = Err("focus_test=cancelled");
                break;
            }
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYUP if message.hwnd == window => {
                let focused = unsafe { GetForegroundWindow() == window && GetFocus() == window };
                if !focused {
                    FOCUS_KEYS.with(FocusKeys::reset);
                    continue;
                }
                if message.message == WM_KEYDOWN && message.wParam == usize::from(VK_ESCAPE) {
                    outcome = Err("focus_test=cancelled");
                    break;
                }
                if message.wParam == usize::from(VK_F8) {
                    match message.message {
                        WM_KEYDOWN => {
                            let was_down = message.lParam & (1 << 30) != 0;
                            FOCUS_KEYS.with(|keys| keys.f8_down(was_down));
                        }
                        WM_KEYUP if FOCUS_KEYS.with(FocusKeys::f8_up) => {
                            outcome = Ok(());
                            break;
                        }
                        WM_SYSKEYUP => FOCUS_KEYS.with(FocusKeys::reset),
                        _ => {}
                    }
                }
            }
            _ => {
                unsafe { DispatchMessageW(&message) };
            }
        }
    }

    if unsafe { IsWindow(window) != 0 && DestroyWindow(window) == 0 } {
        return Err(last_error("DestroyWindow (focus test)"));
    }
    outcome.map_err(str::to_owned)?;
    println!("focus_test=received");
    Ok(())
}
