//! Read-only accessibility hit testing. Only the visible Finder content at
//! the drop point may provide a directory, never a frontmost-window guess.
use objc2_app_kit::NSRunningApplication;
use objc2_foundation::{
    NSNumber, NSString, NSURLIsPackageKey, NSURLResourceKey, NSURLVolumeIsLocalKey, NSURL,
};
use std::{ffi::c_void, path::PathBuf, ptr};

type Ref = *const c_void;
extern "C" {
    fn tetituts_copy_finder_url(window: Ref) -> Ref;
    fn tetituts_request_finder_read();
}

pub(super) fn request_read_access() {
    // SAFETY: no arguments or pointers retained. Runs outside AppKit's queue.
    unsafe { tetituts_request_finder_read() }
}
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateSystemWide() -> Ref;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementCopyElementAtPosition(element: Ref, x: f32, y: f32, result: *mut Ref) -> i32;
    fn AXUIElementCopyAttributeValue(element: Ref, key: Ref, result: *mut Ref) -> i32;
    fn AXUIElementGetPid(element: Ref, pid: *mut i32) -> i32;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFGetTypeID(value: Ref) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFURLGetTypeID() -> usize;
    fn CFRelease(value: Ref);
    fn CFEqual(left: Ref, right: Ref) -> u8;
}

// Every owned reference comes from a Create/Copy function. Type check
// attributes before treating a CF string or URL as its Foundation equivalent.
struct Owned(Ref);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}
impl Owned {
    fn from(p: Ref) -> Option<Self> {
        if p.is_null() {
            None
        } else {
            Some(Self(p))
        }
    }
    fn hit(&self, x: i32, y: i32) -> Option<Self> {
        let mut p = ptr::null();
        if unsafe { AXUIElementCopyElementAtPosition(self.0, x as f32, y as f32, &mut p) } != 0 {
            return None;
        }
        Self::from(p)
    }
    fn get(&self, name: &str) -> Option<Self> {
        let key = NSString::from_str(name);
        let mut p = ptr::null();
        unsafe {
            if CFGetTypeID(self.0) != AXUIElementGetTypeID() {
                return None;
            }
            if AXUIElementCopyAttributeValue(self.0, ptr::from_ref(&*key).cast(), &mut p) != 0 {
                return None;
            }
        }
        Self::from(p)
    }
    fn text(&self) -> Option<String> {
        unsafe {
            if CFGetTypeID(self.0) != CFStringGetTypeID() {
                return None;
            }
            Some((&*self.0.cast::<NSString>()).to_string())
        }
    }
    fn directory(&self) -> Option<PathBuf> {
        let path = unsafe {
            if CFGetTypeID(self.0) == CFURLGetTypeID() {
                file_path(&*self.0.cast::<NSURL>())?
            } else {
                let value = self.text()?;
                if value.starts_with('/') {
                    PathBuf::from(value)
                } else {
                    file_path(&*NSURL::URLWithString(&NSString::from_str(&value))?)?
                }
            }
        };
        local_directory(path)
    }
}

fn file_path(url: &NSURL) -> Option<PathBuf> {
    if !url.isFileURL()
        || url
            .host()
            .is_some_and(|h| !matches!(h.to_string().as_str(), "" | "localhost"))
    {
        return None;
    }
    Some(PathBuf::from(url.path()?.to_string()))
}

fn flag(url: &NSURL, key: &NSURLResourceKey) -> Option<bool> {
    let mut v = None;
    // SAFETY: both keys used here have NSNumber results. Check the class.
    unsafe { url.getResourceValue_forKey_error(&mut v, key) }.ok()?;
    Some(v?.downcast::<NSNumber>().ok()?.boolValue())
}

fn local_directory(path: PathBuf) -> Option<PathBuf> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
    unsafe {
        if !flag(&url, NSURLVolumeIsLocalKey)? || flag(&url, NSURLIsPackageKey)? {
            return None;
        }
    }
    path.symlink_metadata().ok()?.is_dir().then_some(path)
}

fn target(hit: &Owned) -> Option<PathBuf> {
    let mut pid = 0;
    if unsafe { AXUIElementGetPid(hit.0, &mut pid) } != 0 || pid <= 0 {
        return None;
    }
    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?;
    if app.bundleIdentifier()?.to_string() != "com.apple.finder" {
        return None;
    }
    let mut content = false;
    let mut item = false;
    let mut parents = Vec::new();
    for _ in 0..18 {
        let node = parents.last().unwrap_or(hit);
        let role = node.get("AXRole")?.text()?;
        match role.as_str() {
            "AXToolbar" | "AXButton" | "AXMenuBar" | "AXMenu" | "AXSheet" | "AXScrollBar"
            | "AXTextField" | "AXSearchField" | "AXTabGroup" | "AXColumnHeader" | "AXSplitter" => {
                return None
            }
            "AXWindow" => {
                if !content || item {
                    return None;
                }
                let folder = node
                    .get("AXDocument")
                    .or_else(|| node.get("AXURL"))
                    .or_else(|| {
                        // SAFETY: AXRole confirmed the element is a window.
                        // The bridge returns an owned CFString or null.
                        Owned::from(unsafe { tetituts_copy_finder_url(node.0) })
                    })?;
                return folder.directory();
            }
            "AXApplication" => {
                // Only a Finder desktop content view has no intervening window.
                if !content || item || hit.get("AXWindow").is_some() {
                    return None;
                }
                return local_directory(PathBuf::from(std::env::var_os("HOME")?).join("Desktop"));
            }
            "AXScrollArea" | "AXList" | "AXOutline" | "AXTable" | "AXBrowser" => content = true,
            "AXRow" | "AXCell" | "AXImage" | "AXIcon" | "AXStaticText" | "AXLink" => item = true,
            _ => {}
        }
        // A real item URL can select a child folder. An unresolvable item
        // must not fall through to the parent (or the incoming directory).
        if let Some(url) = node.get("AXURL") {
            return url.directory();
        }
        parents.push(node.get("AXParent")?);
    }
    None
}

pub(super) fn resolve(x: i32, y: i32) -> Option<PathBuf> {
    if !crate::capture::accessibility_trusted() {
        return None;
    }
    let system = Owned::from(unsafe { AXUIElementCreateSystemWide() })?;
    let hit = system.hit(x, y)?;
    let folder = target(&hit)?;
    let check = system.hit(x, y)?;
    if unsafe { CFEqual(hit.0, check.0) } == 0 {
        return None;
    }
    Some(folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a visible local Finder test folder and authorized Mac test host"]
    fn live_finder_folder_at_point() {
        let read = |name| std::env::var(name).unwrap();
        let expected = PathBuf::from(read("FINDER_TEST_FOLDER"))
            .canonicalize()
            .unwrap();
        let x = read("FINDER_TEST_X").parse().unwrap();
        let y = read("FINDER_TEST_Y").parse().unwrap();
        for _ in 0..2 {
            let dir = objc2::rc::autoreleasepool(|_| resolve(x, y));
            assert!(dir.and_then(|p| p.canonicalize().ok()).as_ref() == Some(&expected));
        }
    }

    #[test]
    fn resolve_local_file_url_and_reject_network_files_and_packages() {
        objc2::rc::autoreleasepool(|_| {
            let dir = std::env::temp_dir().join(format!("tetituts test {}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let url = NSURL::fileURLWithPath(&NSString::from_str(dir.to_str().unwrap()));
            assert_eq!(file_path(&url).as_ref(), Some(&dir));
            assert_eq!(local_directory(dir.clone()), Some(dir.clone()));
            let file = dir.join("test.txt");
            std::fs::write(&file, b"test").unwrap();
            assert!(local_directory(file.clone()).is_none());
            for s in [
                "smb://server/volume",
                "file://example.com/share",
                "https://example.org/",
            ] {
                let url = NSURL::URLWithString(&NSString::from_str(s)).unwrap();
                assert!(file_path(&url).is_none());
            }
            std::fs::remove_file(file).unwrap();
            std::fs::remove_dir(dir).unwrap();
        });
    }
}
