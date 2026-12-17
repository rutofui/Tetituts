//! File-only pointer. Never reposition the user's mouse or send input to an
//! application. Resolve the visible Windows shell view locally on release.
use crate::monitor_layout::PhysicalMonitor;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows::Win32::{
    Foundation::POINT,
    Storage::FileSystem::GetDriveTypeW,
    System::{
        Com::{CoCreateInstance, CoTaskMemFree, IServiceProvider, CLSCTX_ALL},
        Variant::VARIANT,
    },
    UI::{
        Accessibility::{
            CUIAutomation, IUIAutomation, UIA_DataItemControlTypeId, UIA_ListControlTypeId,
            UIA_ListItemControlTypeId,
        },
        Shell::{
            FOLDERID_Desktop, IFolderView, IPersistFolder2, IShellBrowser, IShellWindows,
            SHGetKnownFolderPath, SHGetPathFromIDListEx, SID_STopLevelBrowser, ShellWindows,
            GPFIDL_DEFAULT, KF_FLAG_DEFAULT,
        },
    },
};
use windows_core::{Interface, PCWSTR};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT as WinPoint, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
};

fn project(m: &PhysicalMonitor, x: u16, y: u16) -> WinPoint {
    let axis = |base: i32, n: u32, p: u16| {
        base.saturating_add(
            ((u64::from(p) * u64::from(n.saturating_sub(1)) + 32767) / 65535) as i32,
        )
    };
    WinPoint {
        x: axis(m.x, m.w, x),
        y: axis(m.y, m.h, y),
    }
}

// No paths or icons from a peer. This paint handler only draws an arrow and
// the local copy label. Layered + transparent keeps it out of hit testing.
unsafe extern "system" fn paint(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg != WM_PAINT {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut r = RECT::default();
        GetClientRect(hwnd, &mut r);
        let brush = GetStockObject(DC_BRUSH) as _;
        SetDCBrushColor(dc, 0xff00ff);
        FillRect(dc, &r, brush);
        DrawIconEx(
            dc,
            0,
            0,
            LoadCursorW(null_mut(), IDC_ARROW),
            32,
            32,
            0,
            null_mut(),
            DI_NORMAL,
        );
        r.left = 19;
        r.top = 22;
        SetDCBrushColor(dc, 0x814119);
        FillRect(dc, &r, brush);
        SetTextColor(dc, 0xffffff);
        SetBkMode(dc, TRANSPARENT as i32);
        let mut label = [0u16; 40];
        let len = GetWindowTextW(hwnd, label.as_mut_ptr(), label.len() as i32);
        DrawTextW(
            dc,
            label.as_mut_ptr(),
            len,
            &mut r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        EndPaint(hwnd, &ps);
        0
    }
}

pub struct Preview {
    _ole: crate::drag::Drag,
    hwnd: HWND,
    monitor: PhysicalMonitor,
}

impl Preview {
    /// Run on the thread owning the OLE apartment and these windows.
    pub fn pump() {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    pub fn new(id: &str, count: u16) -> Option<Self> {
        let ole = crate::drag::Drag::new().ok()?;
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let monitor = crate::monitors::physical()
                .ok()?
                .into_iter()
                .find(|m| m.id == id)?;
            let class = w!("TetitutsFilePointer");
            let instance = GetModuleHandleW(null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(paint),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&wc);
            let label: Vec<u16> = format!("+ Copy ({count})\0").encode_utf16().collect();
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_LAYERED,
                class,
                label.as_ptr(),
                WS_POPUP,
                0,
                0,
                140,
                50,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let preview = Self {
                hwnd,
                monitor,
                _ole: ole,
            };
            (SetLayeredWindowAttributes(hwnd, 0xff00ff, 255, LWA_COLORKEY) != 0).then_some(preview)
        }
    }
    pub fn show(&self, x: u16, y: u16) {
        let pt = project(&self.monitor, x, y);
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                pt.x,
                pt.y,
                0,
                0,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOSIZE,
            );
            UpdateWindow(self.hwnd);
        }
    }
    pub fn release(self, x: u16, y: u16) -> Option<PathBuf> {
        let pt = project(&self.monitor, x, y);
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
        }
        if !crate::monitors::physical().ok()?.contains(&self.monitor) {
            return None;
        }
        resolve(pt)
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

fn class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n as usize])
}

fn explorer_folder(hit: HWND) -> Option<PathBuf> {
    // Windows 11 can have several tabs in the same top-level HWND. Require
    // the exact visible shell view under the point, never just the active tab.
    unsafe {
        let collection: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        for index in 0..collection.Count().ok()?.min(128) {
            let Ok(item) = collection.Item(&VARIANT::from(index)) else {
                continue;
            };
            let Ok(service) = item.cast::<IServiceProvider>() else {
                continue;
            };
            let Ok(browser) = service.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) else {
                continue;
            };
            let Ok(view) = browser.QueryActiveShellView() else {
                continue;
            };
            let Ok(window) = view.GetWindow() else {
                continue;
            };
            if IsWindowVisible(window.0) == 0 || (hit != window.0 && IsChild(window.0, hit) == 0) {
                continue;
            }
            let folder: IPersistFolder2 = view.cast::<IFolderView>().ok()?.GetFolder().ok()?;
            let pidl = folder.GetCurFolder().ok()?;
            if pidl.is_null() {
                return None;
            }
            let mut buf = vec![0u16; 32768];
            let ok = SHGetPathFromIDListEx(pidl, &mut buf, GPFIDL_DEFAULT).as_bool();
            CoTaskMemFree(Some(pidl.cast()));
            if !ok {
                return None;
            }
            let n = buf.iter().position(|&v| v == 0)?;
            return Some(PathBuf::from(OsString::from_wide(&buf[..n])));
        }
        None
    }
}

fn local_drive(p: &Path) -> bool {
    let Some(bytes) = p.to_str().map(str::as_bytes) else {
        return false;
    };
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || &bytes[1..3] != b":\\" {
        return false;
    }
    let root = [u16::from(bytes[0]), 58, 92, 0];
    // DRIVE_REMOVABLE, DRIVE_FIXED, DRIVE_RAMDISK. Reject mapped shares too.
    matches!(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }, 2 | 3 | 6)
}

fn resolve(pt: WinPoint) -> Option<PathBuf> {
    unsafe {
        let hit = WindowFromPoint(pt);
        if hit.is_null() {
            return None;
        }
        let root = class(GetAncestor(hit, GA_ROOT));
        let base = match root.as_str() {
            "CabinetWClass" | "ExploreWClass" => explorer_folder(hit)?,
            "Progman" | "WorkerW"
                if class(hit) == "SysListView32" && class(GetParent(hit)) == "SHELLDLL_DefView" =>
            {
                let p = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?;
                let path = p.to_string().ok();
                CoTaskMemFree(Some(p.0.cast()));
                PathBuf::from(path?)
            }
            _ => return None,
        };
        if !local_drive(&base) {
            return None;
        }
        // Only a list background or a real local child directory is a
        // destination. Do not treat file icons or shortcuts as blank space.
        let ui: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL).ok()?;
        let mut el = ui.ElementFromPoint(POINT { x: pt.x, y: pt.y }).ok()?;
        let walker = ui.ControlViewWalker().ok()?;
        for _ in 0..10 {
            let kind = el.CurrentControlType().ok()?;
            if kind == UIA_ListItemControlTypeId
                || kind == UIA_DataItemControlTypeId
                || kind == UIA_ListControlTypeId
            {
                let mut path = base;
                if kind != UIA_ListControlTypeId {
                    let name = el.CurrentName().ok()?.to_string();
                    if !child_name(&name) {
                        return None;
                    }
                    path.push(name);
                }
                if WindowFromPoint(pt) != hit || !path.symlink_metadata().ok()?.is_dir() {
                    return None;
                }
                return Some(path);
            }
            el = walker.GetParentElement(&el).ok()?;
        }
        None
    }
}

fn child_name(name: &str) -> bool {
    !name.is_empty() && !name.ends_with(['.', ' ']) && !name.contains(['/', '\\', ':', '\0'])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_to_display_not_virtual_origin() {
        let m = PhysicalMonitor {
            id: "B".into(),
            x: -1920,
            y: 100,
            w: 1920,
            h: 1080,
            dpi: 144,
            primary: false,
        };
        let p = project(&m, 0, 0);
        assert_eq!((p.x, p.y), (-1920, 100));
        let p = project(&m, 65535, 65535);
        assert_eq!((p.x, p.y), (-1, 1179));
    }
    #[test]
    fn restrict_targets_to_local_children() {
        assert!(child_name("My folder"));
        for bad in ["", ".", "..", ".. ", r"..\a", "x/y", "d:", "d:foo", "a\0b"] {
            assert!(!child_name(bad));
        }
        for bad in [
            r"\\server\dir",
            r"\\?\C:\temp",
            "shell:Downloads",
            "C:folder",
        ] {
            assert!(!local_drive(Path::new(bad)));
        }
    }
}
