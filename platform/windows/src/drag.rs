//! Native, copy-only OLE drag of an already published item. The Shell
//! owns the drag loop, the receiving application owns filename conflicts.

use std::io;
use std::path::Path;
use windows::{
    core::HSTRING,
    Win32::{
        Foundation::{
            DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HWND, S_OK,
        },
        System::{
            Com::{CoTaskMemFree, IDataObject},
            Ole::{
                IDropSource, IDropSourceNotify, IDropSourceNotify_Impl, IDropSource_Impl,
                OleInitialize, OleUninitialize, DROPEFFECT, DROPEFFECT_COPY,
            },
            SystemServices::{MK_LBUTTON, MK_MBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS},
        },
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
            Shell::{
                BHID_DataObject, Common::ITEMIDLIST, SHCreateShellItemArrayFromIDLists,
                SHDoDragDrop, SHParseDisplayName,
            },
            WindowsAndMessaging::{GetForegroundWindow, IsChild, LoadCursorW, SetCursor, IDC_NO},
        },
    },
};

use windows_core::{implement, BOOL, HRESULT};

// WebView2 registers a child drop target. Accepting our own drag there
// would replace an unrelated send draft. OLE identifies the actual target
// even when a window from another application overlaps the source.
#[implement(IDropSource, IDropSourceNotify, Agile = false)]
struct CopySource {
    owner: HWND,
    inside: std::cell::Cell<bool>,
}

impl CopySource {
    fn for_window(owner: HWND) -> IDropSource {
        Self {
            owner,
            inside: std::cell::Cell::new(false),
        }
        .into()
    }
}

impl IDropSourceNotify_Impl for CopySource_Impl {
    fn DragEnterTarget(&self, target: HWND) -> windows_core::Result<()> {
        // SAFETY: IsChild only queries the two handles supplied by the UI thread.
        self.inside
            .set(self.owner == target || unsafe { IsChild(self.owner, target) }.as_bool());
        Ok(())
    }

    fn DragLeaveTarget(&self) -> windows_core::Result<()> {
        self.inside.set(false);
        Ok(())
    }
}

impl IDropSource_Impl for CopySource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() || keys.0 & (MK_RBUTTON.0 | MK_MBUTTON.0) != 0 {
            DRAGDROP_S_CANCEL
        } else if keys.contains(MK_LBUTTON) {
            S_OK
        } else if self.inside.get() {
            DRAGDROP_S_CANCEL
        } else {
            DRAGDROP_S_DROP
        }
    }

    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        if self.inside.get() {
            // SAFETY: this shared system cursor is borrowed only for this drag.
            unsafe {
                if let Ok(cursor) = LoadCursorW(None, IDC_NO) {
                    SetCursor(Some(cursor));
                    return S_OK;
                }
            }
        }
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

pub struct Drag {
    // OLE initialization and cleanup must run on the same STA thread.
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

/// Explorer expects a DOS or UNC path, while Rust's canonicalize returns
/// a verbatim path. Reject other device namespaces and lossy conversions.
pub fn shell_path(path: &Path) -> io::Result<String> {
    use std::path::{Component, Prefix};
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    let raw = path.to_str().ok_or_else(invalid)?;
    if !path.is_absolute() || raw.contains(['\0', '"']) {
        return Err(invalid());
    }
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(invalid());
    };
    match prefix.kind() {
        Prefix::VerbatimDisk(_) => Ok(raw[4..].to_owned()),
        Prefix::VerbatimUNC(..) => Ok(format!(r"\\{}", &raw[8..])),
        Prefix::Disk(_) | Prefix::UNC(..) => Ok(raw.to_owned()),
        _ => Err(invalid()),
    }
}

/// Run Shell selection on a dedicated STA, independent of the IPC worker's COM mode.
pub fn reveal(path: &Path) -> io::Result<()> {
    let clean = shell_path(path)?;
    std::thread::Builder::new()
        .name("tetituts-reveal".into())
        .spawn(move || {
            let _ole = Drag::new()?;
            let name = HSTRING::from(clean);
            let mut pidl = std::ptr::null_mut();
            // SAFETY: OleInitialize succeeded. The full PIDL is owned by this thread
            // until the Shell call returns and is freed on either result.
            unsafe {
                SHParseDisplayName(&name, None, &mut pidl, 0, None).map_err(io::Error::other)?;
                let result = windows::Win32::UI::Shell::SHOpenFolderAndSelectItems(pidl, None, 0);
                CoTaskMemFree(Some(pidl.cast()));
                result.map_err(io::Error::other)
            }
        })?
        .join()
        .map_err(|_| io::Error::other("Shell worker stopped"))?
}

impl Drag {
    pub fn new() -> io::Result<Drag> {
        // SAFETY: balance every successful initialization, including S_FALSE.
        unsafe { OleInitialize(None) }.map_err(io::Error::other)?;
        Ok(Self {
            _thread: std::marker::PhantomData,
        })
    }

    pub fn copy(&self, window: isize, path: &Path) -> io::Result<()> {
        let hwnd = HWND(window as *mut _);
        let ready = || {
            // SAFETY: these queries take no borrowed handles.
            unsafe {
                !hwnd.0.is_null()
                    && GetForegroundWindow() == hwnd
                    && GetAsyncKeyState(VK_LBUTTON.0.into()) < 0
            }
        };
        if !ready() || !path.is_absolute() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let data = self.data_object(path)?;
        if !ready() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let source = CopySource::for_window(hwnd);
        // SAFETY: both interfaces and HWND belong to this STA. The source
        // stays alive for the entire call. Never offer MOVE or DELETE.
        unsafe { SHDoDragDrop(Some(hwnd), &data, &source, DROPEFFECT_COPY) }
            .map(|_| ())
            .map_err(io::Error::other)
    }

    pub(crate) fn data_object(&self, path: &Path) -> io::Result<IDataObject> {
        let name = HSTRING::from(shell_path(path)?);
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: the path lives through parsing. The returned absolute PIDL
        // is copied into the Shell array and freed on both success and failure.
        let items = unsafe {
            SHParseDisplayName(&name, None, &mut pidl, 0, None).map_err(io::Error::other)?;
            let array = SHCreateShellItemArrayFromIDLists(&[pidl]);
            CoTaskMemFree(Some(pidl.cast()));
            array.map_err(io::Error::other)?
        };
        // SAFETY: bind to the standard data object for this one Shell item.
        unsafe { items.BindToHandler(None, &BHID_DataObject) }.map_err(io::Error::other)
    }
}

impl Drop for Drag {
    fn drop(&mut self) {
        // SAFETY: !Send guard paired with OleInitialize above.
        unsafe { OleUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
    use windows::Win32::{
        System::{
            Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL},
            Ole::{ReleaseStgMedium, CF_HDROP},
        },
        UI::Shell::{DragQueryFileW, HDROP},
    };

    #[test]
    fn cancel_inside_source_and_resume_on_a_different_target() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HWND_MESSAGE, WS_CHILD,
        };
        use windows_core::{w, Interface};

        let _ole = Drag::new().unwrap();
        // SAFETY: hidden message-only windows, created and destroyed here.
        // No real mouse, cursor feedback or user's desktop is involved.
        unsafe {
            let window = |parent| {
                CreateWindowExW(
                    Default::default(),
                    w!("STATIC"),
                    w!(""),
                    WS_CHILD,
                    0,
                    0,
                    1,
                    1,
                    Some(parent),
                    None,
                    None,
                    None,
                )
                .unwrap()
            };
            let owner = window(HWND_MESSAGE);
            let child = window(owner);
            let other = window(HWND_MESSAGE);
            let source = CopySource::for_window(owner);
            let notify: IDropSourceNotify = source.cast().unwrap();
            for target in [owner, child] {
                notify.DragEnterTarget(target).unwrap();
                assert_eq!(source.QueryContinueDrag(false, MK_LBUTTON), S_OK);
                assert_eq!(
                    source.QueryContinueDrag(false, MODIFIERKEYS_FLAGS(0)),
                    DRAGDROP_S_CANCEL
                );
                notify.DragLeaveTarget().unwrap();
            }
            notify.DragEnterTarget(other).unwrap();
            assert_eq!(
                source.QueryContinueDrag(true, MK_LBUTTON),
                DRAGDROP_S_CANCEL
            );
            assert_eq!(
                source.QueryContinueDrag(false, MK_RBUTTON),
                DRAGDROP_S_CANCEL
            );
            assert_eq!(
                source.QueryContinueDrag(false, MODIFIERKEYS_FLAGS(0)),
                DRAGDROP_S_DROP
            );
            assert_eq!(
                source.GiveFeedback(DROPEFFECT_COPY),
                DRAGDROP_S_USEDEFAULTCURSORS
            );
            DestroyWindow(other).unwrap();
            DestroyWindow(owner).unwrap();
        }
    }

    #[test]
    fn shell_names_preserve_dos_and_unc_but_reject_device_namespaces() {
        for (path, expected) in [
            (r"C:\Terima\日", r"C:\Terima\日"),
            (r"\\?\C:\Terima\日", r"C:\Terima\日"),
            (r"\\?\UNC\server\share\a b", r"\\server\share\a b"),
            (r"\\server\share\a b", r"\\server\share\a b"),
        ] {
            assert_eq!(shell_path(Path::new(path)).unwrap(), expected);
        }
        for path in [
            r"\\.\PhysicalDrive0",
            r"\\?\GLOBALROOT\Device\Harddisk0",
            r"relative",
            r"C:file",
            r"\folder",
            "C:\\bad\"path",
            "C:\\bad\0path",
        ] {
            assert!(shell_path(Path::new(path)).is_err(), "{path:?}");
        }
    }

    #[test]
    fn explorer_receives_only_the_published_shell_item() {
        let drag = Drag::new().unwrap();
        let dir = std::env::temp_dir().join(format!("tetituts-ole-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("résumé #1 🌱.txt");
        std::fs::write(&file, b"received").unwrap();
        for item in [&file, &dir] {
            let published = item.canonicalize().unwrap();
            let object = drag.data_object(&published).unwrap();
            let format = FORMATETC {
                cfFormat: CF_HDROP.0,
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
                ..Default::default()
            };
            // SAFETY: request CF_HDROP backed by HGLOBAL. Query the borrowed
            // handle only until ReleaseStgMedium releases the Shell storage.
            let (count, path) = unsafe {
                let mut medium = object.GetData(&format).unwrap();
                assert_eq!(medium.tymed, TYMED_HGLOBAL.0 as u32);
                let drop = HDROP(medium.u.hGlobal.0);
                let count = DragQueryFileW(drop, u32::MAX, None);
                let mut name = vec![0; DragQueryFileW(drop, 0, None) as usize + 1];
                let len = DragQueryFileW(drop, 0, Some(&mut name));
                ReleaseStgMedium(&mut medium);
                (
                    count,
                    PathBuf::from(OsString::from_wide(&name[..len as usize])),
                )
            };
            assert_eq!(count, 1);
            assert_eq!(path.canonicalize().unwrap(), published);
        }
        assert_eq!(std::fs::read(&file).unwrap(), b"received");
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
