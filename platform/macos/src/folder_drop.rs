//! A file-only, nonactivating pointer. AppKit windows live on the main
//! queue. Resolving the Finder target is confined to the receiving Mac.
use crate::monitors;
use dispatch2::DispatchQueue;
use objc2::{
    rc::{autoreleasepool, Retained},
    MainThreadOnly,
};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSPanel, NSTextField, NSWindowCollectionBehavior as Behavior,
    NSWindowStyleMask,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString};
use std::{cell::RefCell, path::PathBuf};
use tetituts::{layout::denormalize, proto::MonitorInfo};

mod finder;

/// Ask once per launch when this Mac can receive folder drops. A system
/// prompt must never block the drag listener or run inside a release timeout.
pub fn request_finder_access() {
    static REQUEST: std::sync::Once = std::sync::Once::new();
    REQUEST.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("tetituts-finder-access".into())
            .spawn(finder::request_read_access);
    });
}

pub(crate) fn main_thread(f: impl FnOnce(MainThreadMarker) + Send) {
    if let Some(mtm) = MainThreadMarker::new() {
        f(mtm);
    } else {
        DispatchQueue::main().exec_sync(|| {
            if let Some(mtm) = MainThreadMarker::new() {
                f(mtm);
            }
        });
    }
}

pub(crate) fn panel(mtm: MainThreadMarker, rect: NSRect) -> Retained<NSPanel> {
    let win = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        rect,
        NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    // SAFETY: a Retained owns the panel, not the AppKit close action.
    unsafe { win.setReleasedWhenClosed(false) };
    win.setHidesOnDeactivate(false);
    win.setOpaque(false);
    win.setHasShadow(false);
    win.setLevel(26);
    win.setCollectionBehavior(
        Behavior::CanJoinAllSpaces
            | Behavior::FullScreenAuxiliary
            | Behavior::Stationary
            | Behavior::IgnoresCycle,
    );
    win
}

thread_local! {
    static POINTER:RefCell<Option<Retained<NSPanel>>>=const{RefCell::new(None)};
}

pub struct Preview {
    monitor: MonitorInfo,
    primary_height: u32,
    visible: bool,
}

impl Preview {
    // AppKit has its own main run loop.
    pub fn pump() {}
    pub fn new(id: &str, count: u16) -> Option<Self> {
        if !crate::capture::accessibility_trusted() {
            return None;
        }
        let monitors = monitors::snapshot().ok()?;
        let primary_height = monitors.iter().find(|m| m.primary)?.h;
        let monitor = monitors.into_iter().find(|m| m.id == id)?;
        let mut result = Self {
            monitor,
            primary_height,
            visible: false,
        };
        main_thread(|mtm| {
            let rect = NSRect::new(NSPoint::new(0., 0.), NSSize::new(133., 30.));
            let win = panel(mtm, rect);
            win.setIgnoresMouseEvents(true);
            win.setBackgroundColor(Some(&NSColor::systemBlueColor()));
            let label = NSTextField::labelWithString(
                &NSString::from_str(&format!(" ↖  + Copy ({count})")),
                mtm,
            );
            label.setTextColor(Some(&NSColor::whiteColor()));
            win.setContentView(Some(&label));
            POINTER.with(|slot| {
                if let Some(old) = slot.replace(Some(win)) {
                    old.orderOut(None);
                }
            });
            result.visible = true;
        });
        result.visible.then_some(result)
    }
    fn point(&self, x: u16, y: u16) -> (i32, i32) {
        let m = &self.monitor;
        (
            m.x.saturating_add(denormalize(x, m.w)),
            m.y.saturating_add(denormalize(y, m.h)),
        )
    }
    pub fn show(&self, x: u16, y: u16) {
        let (x, y) = self.point(x, y);
        main_thread(|_| {
            POINTER.with(|slot| {
                if let Some(win) = slot.borrow().as_ref() {
                    win.setFrameOrigin(NSPoint::new(
                        f64::from(x) - 2.,
                        f64::from(self.primary_height) - f64::from(y) - 28.,
                    ));
                    if !win.isVisible() {
                        win.orderFrontRegardless();
                    }
                }
            })
        });
    }
    fn hide(&mut self) {
        if self.visible {
            main_thread(|_| {
                POINTER.with(|slot| {
                    if let Some(win) = slot.take() {
                        win.orderOut(None);
                    }
                })
            });
            self.visible = false;
        }
    }
    pub fn release(mut self, x: u16, y: u16) -> Option<PathBuf> {
        self.hide();
        let displays = monitors::snapshot().ok()?;
        if !displays.contains(&self.monitor)
            || !displays
                .iter()
                .any(|m| m.primary && m.h == self.primary_height)
        {
            return None;
        }
        let (x, y) = self.point(x, y);
        autoreleasepool(|_| finder::resolve(x, y))
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.hide();
    }
}
