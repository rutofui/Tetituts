//! Local Explorer source probe. Run with `copy` or `cancel` on an interactive desktop.
#[cfg(not(windows))]
fn main() {
    eprintln!("This probe requires Windows Explorer.");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() -> Result<(), String> {
    explorer::run()
}

#[cfg(windows)]
mod explorer {
    use std::{
        ffi::c_void,
        io::{self, Write},
        ptr::{null, null_mut},
        sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        time::Instant,
    };
    use windows_sys::{
        core::{w, IID_IUnknown, IUnknown_Vtbl, GUID, HRESULT},
        Win32::{
            Foundation::*,
            Graphics::Gdi::COLOR_WINDOW,
            System::{
                Com::{DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL},
                LibraryLoader::GetModuleHandleW,
                Ole::*,
                Threading::GetCurrentThreadId,
            },
            UI::{
                Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
                Shell::DragQueryFileW,
                WindowsAndMessaging::*,
            },
        },
    };

    const MK_LBUTTON: u32 = 1;
    const WIDTH: i32 = 240;
    const HEIGHT: i32 = 100;
    type Object = *mut c_void;
    type Enter = unsafe extern "system" fn(Object, Object, u32, POINTL, *mut u32) -> HRESULT;
    #[repr(C)]
    struct DropTable {
        unknown: IUnknown_Vtbl,
        enter: Enter,
        over: unsafe extern "system" fn(Object, u32, POINTL, *mut u32) -> HRESULT,
        leave: unsafe extern "system" fn(Object) -> HRESULT,
        drop: Enter,
    }

    // Only the ABI prefix through IDataObject::GetData is used.
    #[repr(C)]
    struct DataTable {
        unknown: IUnknown_Vtbl,
        get_data: unsafe extern "system" fn(Object, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    }

    #[repr(C)]
    struct Target {
        table: &'static DropTable,
        refs: AtomicU32,
        copy_preview: bool,
        readable: AtomicBool,
    }

    unsafe extern "system" fn query(this: Object, iid: *const GUID, out: *mut Object) -> HRESULT {
        if out.is_null() {
            return E_POINTER;
        }
        *out = null_mut();
        let Some(id) = iid.as_ref() else {
            return E_POINTER;
        };
        let drop_id = GUID::from_u128(0x00000122_0000_0000_c000_000000000046);
        for known in [IID_IUnknown, drop_id] {
            if (id.data1, id.data2, id.data3, id.data4)
                == (known.data1, known.data2, known.data3, known.data4)
            {
                add_ref(this);
                *out = this;
                return S_OK;
            }
        }
        E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: Object) -> u32 {
        (*this.cast::<Target>()).refs.fetch_add(1, Relaxed) + 1
    }

    unsafe extern "system" fn release(this: Object) -> u32 {
        let remaining = (*this.cast::<Target>())
            .refs
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel)
            - 1;
        if remaining == 0 {
            drop(Box::from_raw(this.cast::<Target>()));
        }
        remaining
    }

    unsafe fn paths(data: Object) -> Result<Vec<String>, String> {
        let table = &**data.cast::<*const DataTable>();
        let format = FORMATETC {
            cfFormat: CF_HDROP,
            dwAspect: DVASPECT_CONTENT,
            lindex: -1,
            tymed: TYMED_HGLOBAL as u32,
            ..Default::default()
        };
        let mut medium = STGMEDIUM::default();
        let hr = (table.get_data)(data, &format, &mut medium);
        if hr != S_OK {
            return Err(format!("GetData HRESULT={hr:#010x}"));
        }
        let result = (|| {
            if medium.tymed != format.tymed || medium.u.hGlobal.is_null() {
                return Err("missing HGLOBAL".into());
            }
            let hdrop = medium.u.hGlobal;
            let count = DragQueryFileW(hdrop, u32::MAX, null_mut(), 0);
            if !(1..=10_000).contains(&count) {
                return Err(format!("unexpected path count={count}"));
            }
            let mut names = Vec::new();
            let mut units_total = 0;
            for index in 0..count {
                let len = DragQueryFileW(hdrop, index, null_mut(), 0);
                if !(1..=32_767).contains(&len) || units_total + len > 4_000_000 {
                    return Err(format!(
                        "path metadata exceeds probe limit at index={index}"
                    ));
                }
                units_total += len;
                let mut buf = vec![0; len as usize + 1];
                if DragQueryFileW(hdrop, index, buf.as_mut_ptr(), len + 1) != len {
                    return Err(format!("unreadable path index={index}"));
                }
                names.push(String::from_utf16_lossy(&buf[..len as usize]));
            }
            Ok(names)
        })();
        ReleaseStgMedium(&mut medium);
        result
    }

    unsafe extern "system" fn enter(
        this: Object,
        data: Object,
        keys: u32,
        pt: POINTL,
        effect: *mut u32,
    ) -> HRESULT {
        let target = &*this.cast::<Target>();
        target.readable.store(false, Relaxed);
        if effect.is_null() {
            return E_POINTER;
        }
        let allowed = *effect;
        *effect = DROPEFFECT_NONE;
        let started = Instant::now();
        // MK_LBUTTON in the OLE event plus current OS button state on each side of GetData.
        let held_before = keys & MK_LBUTTON != 0 && GetAsyncKeyState(VK_LBUTTON.into()) < 0;
        let _ = writeln!(io::stdout(), "DragEnter tid={} x={} y={} keys={keys:#x} held_before={held_before} allowed={allowed:#x}", GetCurrentThreadId(), pt.x, pt.y);
        if !held_before || data.is_null() {
            return S_OK;
        }
        let found = paths(data);
        let held_after = GetAsyncKeyState(VK_LBUTTON.into()) < 0;
        let elapsed = started.elapsed().as_millis();
        match found {
            Ok(names) => {
                target.readable.store(held_after, Relaxed);
                if target.copy_preview && held_after {
                    *effect = allowed & DROPEFFECT_COPY;
                }
                let _ = writeln!(io::stdout(), "CF_HDROP count={} held_after={held_after} elapsed_ms={elapsed} hover_effect={} paths={names:?}", names.len(), *effect);
            }
            Err(reason) => {
                let _ = writeln!(
                    io::stdout(),
                    "CF_HDROP error={reason} held_after={held_after}"
                );
            }
        }
        S_OK
    }

    unsafe extern "system" fn over(
        this: Object,
        keys: u32,
        _: POINTL,
        effect: *mut u32,
    ) -> HRESULT {
        if effect.is_null() {
            return E_POINTER;
        }
        let target = &*this.cast::<Target>();
        *effect = if target.copy_preview && target.readable.load(Relaxed) && keys & MK_LBUTTON != 0
        {
            *effect & DROPEFFECT_COPY
        } else {
            DROPEFFECT_NONE
        };
        S_OK
    }

    unsafe extern "system" fn leave(this: Object) -> HRESULT {
        (*this.cast::<Target>()).readable.store(false, Relaxed);
        let _ = writeln!(io::stdout(), "DragLeave tid={}", GetCurrentThreadId());
        S_OK
    }

    unsafe extern "system" fn reject(
        this: Object,
        _: Object,
        _: u32,
        _: POINTL,
        effect: *mut u32,
    ) -> HRESULT {
        if effect.is_null() {
            return E_POINTER;
        }
        *effect = DROPEFFECT_NONE;
        (*this.cast::<Target>()).readable.store(false, Relaxed);
        let _ = writeln!(
            io::stdout(),
            "Drop tid={} effect=NONE",
            GetCurrentThreadId()
        );
        S_OK
    }

    static TABLE: DropTable = DropTable {
        unknown: IUnknown_Vtbl {
            QueryInterface: query,
            AddRef: add_ref,
            Release: release,
        },
        enter,
        over,
        leave,
        drop: reject,
    };

    unsafe fn edge_position() -> Result<(i32, i32), String> {
        let mut area = RECT::default();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut area).cast(), 0) == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok((
            area.right - WIDTH,
            area.top + (area.bottom - area.top - HEIGHT) / 2,
        ))
    }

    unsafe extern "system" fn window(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if matches!(msg, WM_DISPLAYCHANGE | WM_SETTINGCHANGE) {
            if let Ok((x, y)) = edge_position() {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    x,
                    y,
                    0,
                    0,
                    SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        if msg == WM_CLOSE {
            PostQuitMessage(0);
            return 0;
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }

    unsafe fn session(copy_preview: bool) -> Result<(), String> {
        let class = WNDCLASSW {
            hInstance: GetModuleHandleW(null()),
            lpfnWndProc: Some(window),
            lpszClassName: w!("TetitutsExplorerProbe"),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_WINDOW + 1) as _,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        let (x, y) = edge_position()?;
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            class.lpszClassName,
            w!("Explorer drag probe"),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            WIDTH,
            HEIGHT,
            null_mut(),
            null_mut(),
            class.hInstance,
            null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        let target = Box::into_raw(Box::new(Target {
            table: &TABLE,
            refs: AtomicU32::new(1),
            copy_preview,
            readable: AtomicBool::new(false),
        }))
        .cast();
        let hr = RegisterDragDrop(hwnd, target);
        release(target);
        if hr != S_OK {
            DestroyWindow(hwnd);
            return Err(format!("RegisterDragDrop HRESULT={hr:#010x}"));
        }
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = writeln!(io::stdout(), "STA tid={} copy_preview={copy_preview}; drag into the blank client area. Close window to exit.", GetCurrentThreadId());
        let mut msg = MSG::default();
        let result = loop {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                -1 => break Err(io::Error::last_os_error().to_string()),
                0 => break Ok(()),
                _ => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        };
        let revoke = RevokeDragDrop(hwnd);
        DestroyWindow(hwnd);
        if revoke != S_OK {
            return Err(format!("RevokeDragDrop HRESULT={revoke:#010x}"));
        }
        result
    }

    pub fn run() -> Result<(), String> {
        let mut args = std::env::args().skip(1);
        let copy_preview = match (args.next().as_deref(), args.next()) {
            (Some("copy"), None) => true,
            (Some("cancel"), None) => false,
            _ => return Err("usage: drag_probe.exe copy|cancel".into()),
        };
        unsafe {
            let hr = OleInitialize(null());
            if hr < 0 {
                return Err(format!("OleInitialize HRESULT={hr:#010x}"));
            }
            let result = session(copy_preview);
            OleUninitialize();
            result
        }
    }
}
