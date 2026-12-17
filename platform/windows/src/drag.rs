//! Native, copy-only OLE drag of an already published item. The Shell owns
//! the drag loop and handles Escape, rejected drops and filename conflicts.

use std::io;
use std::path::Path;
use windows::{
    core::HSTRING,
    Win32::{
        Foundation::HWND,
        System::{
            Com::{CoTaskMemFree, IDataObject},
            Ole::{OleInitialize, OleUninitialize, DROPEFFECT_COPY},
        },
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
            Shell::{
                BHID_DataObject, Common::ITEMIDLIST, SHCreateShellItemArrayFromIDLists,
                SHDoDragDrop, SHParseDisplayName,
            },
            WindowsAndMessaging::GetForegroundWindow,
        },
    },
};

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
        // SAFETY: HWND belongs to the active UI thread. The Shell supplies
        // its default IDropSource. Never offer MOVE or DELETE.
        unsafe { SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY) }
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
