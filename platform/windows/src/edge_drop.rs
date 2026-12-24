//! Explorer drag source adapter. OLE supplies the selection while the button
//! is down. Routing and I/O live outside the STA, behind the touch callback.
use crate::monitor_layout::{arrange, PhysicalMonitor};
use std::{
    cell::{Cell, RefCell},
    io,
    path::{Component, PathBuf, Prefix},
    ptr::{null, null_mut},
    rc::Rc,
    sync::mpsc::{Receiver, TryRecvError},
    sync::{
        atomic::{AtomicI32, AtomicU8, Ordering},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};
use tetituts::ports::{SharedDragSource, SharedMotion};
use tetituts::{layout_doc::SideName, proto::MonitorInfo};
use windows::Win32::{
    Foundation::{HWND, POINTL},
    System::{
        Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL},
        Ole::{
            IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
            CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
        },
        SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS, SS_BLACKRECT, SS_NOTIFY},
    },
    UI::Shell::{DragQueryFileW, HDROP},
};
use windows_core::{implement, Ref};
use windows_sys::{
    core::w,
    Win32::Foundation::POINT,
    Win32::UI::{
        HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Release,
    Contact,
    CrossScreen,
}

/// The caller owns the binding (device, session and layout). Keep it intact
/// from registration to the touch, even if the current routing table changes.
pub struct Edge<T> {
    pub monitor: MonitorInfo,
    pub side: SideName,
    pub start: u32,
    pub end: u32,
    pub binding: T,
    pub trigger: Trigger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Strip {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl<T> Edge<T> {
    fn strip(&self, p: &PhysicalMonitor) -> Option<Strip> {
        let vertical = matches!(self.side, SideName::Left | SideName::Right);
        let (len, pixels) = if vertical {
            (self.monitor.h, p.h)
        } else {
            (self.monitor.w, p.w)
        };
        if self.start >= self.end || self.end > len || p.w < 16 || p.h < 16 {
            return None;
        }
        let project = |v| (u64::from(v) * u64::from(pixels) / u64::from(len)) as i64;
        // Leave space at corners and junctions shared by different peers.
        let thickness = 4;
        let first = project(self.start) + thickness;
        let span = project(self.end) - thickness - first;
        if span <= 0 {
            return None;
        }
        let (left, top) = (i64::from(p.x), i64::from(p.y));
        let (x, y, w, h) = match self.side {
            SideName::Left => (left, top + first, thickness, span),
            SideName::Right => (
                left + i64::from(p.w) - thickness,
                top + first,
                thickness,
                span,
            ),
            SideName::Top => (left + first, top, span, thickness),
            SideName::Bottom => (
                left + first,
                top + i64::from(p.h) - thickness,
                span,
                thickness,
            ),
        };
        Some(Strip {
            x: x.try_into().ok()?,
            y: y.try_into().ok()?,
            w: w.try_into().ok()?,
            h: h.try_into().ok()?,
        })
    }
}

fn held() -> bool {
    unsafe { GetAsyncKeyState(VK_LBUTTON.into()) < 0 }
}

fn selection(data: &IDataObject) -> Option<Vec<PathBuf>> {
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    };
    // Borrow the HGLOBAL only until ReleaseStgMedium. Reject the entire
    // selection if it cannot be represented by the normal local file picker.
    unsafe {
        let mut medium = data.GetData(&format).ok()?;
        let result = (|| {
            if medium.tymed != TYMED_HGLOBAL.0 as u32 || medium.u.hGlobal.0.is_null() {
                return None;
            }
            let drop = HDROP(medium.u.hGlobal.0);
            let count = DragQueryFileW(drop, u32::MAX, None);
            if !(1..=10_000).contains(&count) {
                return None;
            }
            let mut left = 4_000_000u32;
            let mut paths = Vec::with_capacity(count as usize);
            for index in 0..count {
                let len = DragQueryFileW(drop, index, None);
                if !(1..=4096).contains(&len) {
                    return None;
                }
                left = left.checked_sub(len)?;
                let mut buf = vec![0; len as usize + 1];
                if DragQueryFileW(drop, index, Some(&mut buf)) != len {
                    return None;
                }
                let path = PathBuf::from(String::from_utf16(&buf[..len as usize]).ok()?);
                let Component::Prefix(prefix) = path.components().next()? else {
                    return None;
                };
                if !path.is_absolute()
                    || !matches!(prefix.kind(), Prefix::Disk(_))
                    || path.components().any(|c| c == Component::ParentDir)
                {
                    return None;
                }
                paths.push(path);
            }
            Some(paths)
        })();
        ReleaseStgMedium(&mut medium);
        result
    }
}

/// A single physical drag. The source remains in Explorer's OLE loop.
/// Relative movement continues even when Windows clamps its cursor at the edge.
#[derive(Default)]
pub struct Gesture {
    shared: Option<SharedMotion>,
    dx: AtomicI32,
    dy: AtomicI32,
    state: AtomicU8,
    pub along: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Held,
    Released,
    Cancelled,
}

impl Gesture {
    pub fn sample(&self) -> (Phase, i32, i32) {
        let state = match self.state.load(Ordering::Acquire) {
            0 => Phase::Held,
            1 => Phase::Released,
            _ => Phase::Cancelled,
        };
        if let Some(shared) = &self.shared {
            return match shared.sample(state == Phase::Released) {
                Some((dx, dy)) => (state, dx, dy),
                None => (Phase::Cancelled, 0, 0),
            };
        }
        (
            state,
            self.dx.swap(0, Ordering::Relaxed),
            self.dy.swap(0, Ordering::Relaxed),
        )
    }
    fn end(&self, released: bool) {
        let _ = self.state.compare_exchange(
            0,
            if released { 1 } else { 2 },
            Ordering::Release,
            Ordering::Relaxed,
        );
    }
}

pub(crate) static SHARED: SharedDragSource = SharedDragSource::new();
static ACTIVE: Mutex<Weak<Gesture>> = Mutex::new(Weak::new());

pub(crate) fn raw_delta(dx: i32, dy: i32) {
    if let Some(g) = ACTIVE.try_lock().ok().and_then(|w| w.upgrade()) {
        g.dx.fetch_add(dx, Ordering::Relaxed);
        g.dy.fetch_add(dy, Ordering::Relaxed);
    }
}

type Touch = Box<dyn Fn(Vec<PathBuf>, &POINTL) -> bool>;
type Tracking = Rc<RefCell<Option<Arc<Gesture>>>>;

// A normal edge send stages the selection locally until Explorer confirms
// a copy over this exact strip. Leaving it or pressing Esc discards the list.
struct PendingDrop {
    strip: Strip,
    paths: RefCell<Option<Vec<PathBuf>>>,
}

impl PendingDrop {
    fn contains(&self, point: &POINTL) -> bool {
        (0..self.strip.w).contains(&point.x.saturating_sub(self.strip.x))
            && (0..self.strip.h).contains(&point.y.saturating_sub(self.strip.y))
    }

    fn clear(&self) {
        self.paths.borrow_mut().take();
    }
}

// All windows and the shared gesture state belong to the same STA.
#[implement(IDropTarget, Agile = false)]
struct Target {
    consumed: Rc<Cell<bool>>,
    send: Touch,
    window: HWND,
    button_down: fn() -> bool,
    tracking: Tracking,
    pending: Option<Rc<PendingDrop>>,
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        let Some(effect) = (unsafe { effect.as_mut() }) else {
            return Ok(());
        };
        if let Some(pending) = &self.pending {
            pending.clear();
            if !pending.contains(point) {
                *effect = DROPEFFECT_NONE;
                return Ok(());
            }
        }
        let copy = effect.contains(DROPEFFECT_COPY);
        *effect = DROPEFFECT_NONE;
        if !copy || !keys.contains(MK_LBUTTON) || !(self.button_down)() || self.consumed.get() {
            return Ok(());
        }
        let Some(paths) = data.as_ref().and_then(selection) else {
            return Ok(());
        };
        // GetData can pump messages and re-enter the target.
        if !(self.button_down)() || self.consumed.get() {
            return Ok(());
        }
        if let Some(pending) = &self.pending {
            *pending.paths.borrow_mut() = Some(paths);
            *effect = DROPEFFECT_COPY;
            return Ok(());
        }
        self.consumed.set(true);
        if !(self.send)(paths, point) {
            self.consumed.set(false);
            return Ok(());
        }
        *effect = DROPEFFECT_COPY;
        // Keep the remainder of this gesture
        // over our copy-only target so a release cannot move the originals
        // in Explorer. The pump hides it as soon as the button is up.
        unsafe {
            SetLayeredWindowAttributes(self.window.0, 0, 1, LWA_ALPHA);
            SetWindowPos(
                self.window.0,
                HWND_TOPMOST,
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
                SWP_NOACTIVATE,
            );
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        if let Some(out) = unsafe { effect.as_mut() } {
            let active = match &self.pending {
                Some(drop) => {
                    !self.consumed.get() && drop.contains(pt) && drop.paths.borrow().is_some()
                }
                None => self.consumed.get(),
            };
            *out = if active && out.contains(DROPEFFECT_COPY) {
                DROPEFFECT_COPY
            } else {
                DROPEFFECT_NONE
            };
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows_core::Result<()> {
        if let Some(pending) = &self.pending {
            pending.clear();
            return Ok(());
        }
        if let Some(g) = self.tracking.borrow_mut().take() {
            g.end(false);
        }
        Ok(())
    }

    fn Drop(
        &self,
        _: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        self.DragOver(keys, pt, effect)?;
        if let Some(pending) = &self.pending {
            let paths = pending.paths.borrow_mut().take();
            if let (Some(paths), Some(out)) = (paths, unsafe { effect.as_mut() }) {
                if out.contains(DROPEFFECT_COPY) {
                    self.consumed.set(true);
                    if !(self.send)(paths, pt) {
                        *out = DROPEFFECT_NONE;
                    }
                }
            }
            return Ok(());
        }
        if let Some(g) = self.tracking.borrow_mut().take() {
            g.end(unsafe { effect.as_ref() }.is_some_and(|e| e.contains(DROPEFFECT_COPY)));
        }
        Ok(())
    }
}

struct Window {
    hwnd: HWND,
    strip: Strip,
    pending: Option<Rc<PendingDrop>>,
}

impl Window {
    fn new(
        strip: Strip,
        consumed: Rc<Cell<bool>>,
        tracking: Tracking,
        trigger: Trigger,
        send: Touch,
    ) -> io::Result<Self> {
        // Built-in static class, hidden between gestures. No focus or taskbar entry.
        unsafe {
            let hwnd = HWND(CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TOPMOST,
                w!("STATIC"),
                w!("Tetituts"),
                WS_POPUP | SS_BLACKRECT.0 | SS_NOTIFY.0,
                strip.x,
                strip.y,
                strip.w,
                strip.h,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            ));
            if hwnd.0.is_null() {
                return Err(io::Error::last_os_error());
            }
            let pending = (trigger == Trigger::Release).then(|| {
                Rc::new(PendingDrop {
                    strip,
                    paths: RefCell::default(),
                })
            });
            let target: IDropTarget = Target {
                pending: pending.clone(),
                consumed,
                send,
                window: hwnd,
                button_down: held,
                tracking,
            }
            .into();
            if let Err(e) = RegisterDragDrop(hwnd, &target) {
                DestroyWindow(hwnd.0);
                return Err(io::Error::other(e));
            }
            Ok(Self {
                hwnd,
                strip,
                pending,
            })
        }
    }

    fn nearby(&self, point: POINT) -> bool {
        let s = self.strip;
        let x = point.x.saturating_sub(s.x);
        let y = point.y.saturating_sub(s.y);
        (-120..s.w + 120).contains(&x) && (-120..s.h + 120).contains(&y)
    }

    fn show(&self) {
        let s = self.strip;
        unsafe {
            SetLayeredWindowAttributes(self.hwnd.0, 0, 135, LWA_ALPHA);
            SetWindowPos(
                self.hwnd.0,
                HWND_TOPMOST,
                s.x,
                s.y,
                s.w,
                s.h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            if let Some(pending) = &self.pending {
                pending.clear();
            }
            let _ = RevokeDragDrop(self.hwnd);
            DestroyWindow(self.hwnd.0);
        }
    }
}

/// Run on a dedicated thread. A disconnected configuration channel shuts
/// down the windows and their OLE apartment. No polling while disabled.
pub fn run<T: Clone + 'static>(
    updates: Receiver<Vec<Edge<T>>>,
    touch: impl Fn(T, Vec<PathBuf>, Option<Arc<Gesture>>) -> bool + 'static,
) -> io::Result<()> {
    let mut ole = None;
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let touch = Rc::new(touch);
    let consumed = Rc::new(Cell::new(false));
    let mut windows: Vec<Window> = vec![];
    let tracking: Tracking = Rc::default();
    let raw = Rc::new(RefCell::new(None));
    let mut released_at = None;
    let mut down = false;
    loop {
        let update = if windows.is_empty() {
            // Do not leave an OLE apartment without a message pump while idle.
            drop(ole.take());
            Some(match updates.recv() {
                Ok(v) => v,
                Err(_) => return Ok(()),
            })
        } else {
            match updates.try_recv() {
                Ok(v) => Some(v),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        };
        if let Some(mut edges) = update {
            for newer in updates.try_iter() {
                edges = newer;
            }
            if let Some(g) = tracking.borrow_mut().take() {
                g.end(false);
            }
            raw.borrow_mut().take();
            windows.clear();
            released_at = None;
            down = held();
            consumed.set(down);
            if edges.is_empty() {
                continue;
            }
            if ole.is_none() {
                ole = Some(crate::drag::Drag::new()?);
            }
            let physical = crate::monitors::physical()?;
            let logical = arrange(&physical);
            for edge in edges {
                let Some(i) = logical.iter().position(|m| m == &edge.monitor) else {
                    continue;
                };
                let Some(strip) = edge.strip(&physical[i]) else {
                    continue;
                };
                let trigger = edge.trigger;
                let cb = touch.clone();
                let active = tracking.clone();
                let sink = raw.clone();
                let send = Box::new(move |paths, point: &POINTL| {
                    if trigger != Trigger::CrossScreen {
                        return cb(edge.binding.clone(), paths, None);
                    }
                    let (start, n, pos) = if matches!(edge.side, SideName::Left | SideName::Right) {
                        (strip.y, strip.h, point.y)
                    } else {
                        (strip.x, strip.w, point.x)
                    };
                    let along = (i64::from(pos.saturating_sub(start).clamp(0, n)) * 65535
                        / i64::from(n)) as u16;
                    let g = Arc::new(Gesture {
                        along,
                        shared: SHARED.bind(),
                        ..Default::default()
                    });
                    if g.shared.is_none() {
                        *sink.borrow_mut() = crate::capture::RawInputSink::install(true);
                        *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(&g);
                    }
                    if !cb(edge.binding.clone(), paths, Some(g.clone())) {
                        return false;
                    }
                    *active.borrow_mut() = Some(g);
                    true
                });
                windows.push(Window::new(
                    strip,
                    consumed.clone(),
                    tracking.clone(),
                    trigger,
                    send,
                )?);
            }
        }
        let pressed = held();
        // Button-up may precede Explorer's COM Drop by one or more pump turns.
        // A missing Drop cancels, it can never grant a destination.
        let waiting = !pressed
            && (tracking.borrow().is_some()
                || windows.iter().any(|w| {
                    w.pending
                        .as_ref()
                        .is_some_and(|d| d.paths.borrow().is_some())
                }))
            && released_at.get_or_insert_with(Instant::now).elapsed() < Duration::from_millis(400);
        if (!pressed && down && !waiting) || (pressed && released_at.is_some()) {
            if let Some(g) = tracking.borrow_mut().take() {
                g.end(false);
            }
            raw.borrow_mut().take();
            released_at = None;
            consumed.set(false);
            for window in &windows {
                if let Some(pending) = &window.pending {
                    pending.clear();
                }
                unsafe {
                    ShowWindow(window.hwnd.0, SW_HIDE);
                }
            }
        }
        down = pressed || waiting;
        if down && !consumed.get() {
            let mut point = POINT::default();
            if unsafe { GetCursorPos(&mut point) } != 0 {
                for window in &windows {
                    if window.nearby(point) && unsafe { IsWindowVisible(window.hwnd.0) } == 0 {
                        window.show();
                    }
                }
            }
        }
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    return Ok(());
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            MsgWaitForMultipleObjectsEx(
                0,
                null(),
                if down { 10 } else { 25 },
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn scaled_segments_preserve_negative_origins_and_leave_junctions_clear() {
        let p = PhysicalMonitor {
            id: "test".into(),
            x: -2400,
            y: -300,
            w: 2400,
            h: 1500,
            dpi: 144,
            primary: true,
        };
        let mut edge = Edge {
            monitor: arrange(std::slice::from_ref(&p)).remove(0),
            side: SideName::Right,
            start: 0,
            end: 500,
            binding: (),
            trigger: Trigger::CrossScreen,
        };
        assert_eq!(
            edge.strip(&p),
            Some(Strip {
                x: -4,
                y: -296,
                w: 4,
                h: 742
            })
        );
        edge.side = SideName::Left;
        edge.start = 500;
        edge.end = 1000;
        assert_eq!(
            edge.strip(&p),
            Some(Strip {
                x: -2400,
                y: 454,
                w: 4,
                h: 742
            })
        );
        edge.side = SideName::Bottom;
        assert_eq!(
            edge.strip(&p),
            Some(Strip {
                x: -1646,
                y: 1196,
                w: 742,
                h: 4
            })
        );
        edge.side = SideName::Top;
        assert_eq!(edge.strip(&p).unwrap().y, -300);
        edge.end = 502;
        assert!(edge.strip(&p).is_none());
        edge.end = 1601;
        assert!(edge.strip(&p).is_none());
    }

    #[test]
    fn shell_touch_queues_once_before_release_and_never_moves() {
        use windows::Win32::System::Ole::DROPEFFECT_MOVE;
        let ole = crate::drag::Drag::new().unwrap();
        let consumed = Rc::new(Cell::new(false));
        let received = Rc::new(RefCell::new(Vec::new()));
        let out = received.clone();
        let window = Window::new(
            Strip {
                x: 0,
                y: 0,
                w: 4,
                h: 200,
            },
            consumed.clone(),
            Rc::default(),
            Trigger::Contact,
            Box::new(|_, _| false),
        )
        .unwrap();
        // Exercise the COM vtable with a real Shell data object, without
        // displaying the window, injecting mouse events or using the network.
        let tracking: Tracking = Rc::default();
        let target: IDropTarget = Target {
            pending: None,
            consumed,
            window: window.hwnd,
            button_down: || true,
            tracking: tracking.clone(),
            send: Box::new(move |paths, _| {
                out.borrow_mut().push(paths);
                true
            }),
        }
        .into();
        let folder = std::env::temp_dir().join(format!("tetituts-edge-{}-é", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let data = ole.data_object(&folder).unwrap();
        let mut effect = DROPEFFECT_MOVE;
        let pt = POINTL { x: 1, y: 30 };
        unsafe {
            target
                .DragEnter(&data, MK_LBUTTON, pt, &mut effect)
                .unwrap();
            assert_eq!(effect, DROPEFFECT_NONE);
            assert!(received.borrow().is_empty());
            target.DragLeave().unwrap();
            effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
            target
                .DragEnter(&data, MK_LBUTTON, pt, &mut effect)
                .unwrap();
            assert_eq!(effect, DROPEFFECT_COPY);
            assert_eq!(received.borrow().len(), 1);
            target.DragOver(MK_LBUTTON, pt, &mut effect).unwrap();
            let cancel = Arc::new(Gesture::default());
            *tracking.borrow_mut() = Some(cancel.clone());
            target.DragLeave().unwrap();
            assert_eq!(cancel.sample().0, Phase::Cancelled);
            target
                .DragEnter(&data, MK_LBUTTON, pt, &mut effect)
                .unwrap();
            let release = Arc::new(Gesture::default());
            *tracking.borrow_mut() = Some(release.clone());
            *ACTIVE.lock().unwrap() = Arc::downgrade(&release);
            raw_delta(-10, 100);
            raw_delta(25, -30);
            assert_eq!(release.sample(), (Phase::Held, 15, 70));
            effect = DROPEFFECT_COPY;
            target
                .Drop(&data, MODIFIERKEYS_FLAGS(0), pt, &mut effect)
                .unwrap();
            assert_eq!(release.sample(), (Phase::Released, 0, 0));
        }
        assert_eq!(received.borrow().len(), 1);
        assert_eq!(
            received.borrow()[0][0].canonicalize().unwrap(),
            folder.canonicalize().unwrap()
        );
        std::fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn shell_edge_drop_requires_one_copy_release_on_the_same_strip() {
        use windows::Win32::System::Ole::DROPEFFECT_MOVE;
        let ole = crate::drag::Drag::new().unwrap();
        let folder = std::env::temp_dir().join(format!("tetituts-drop-{}-é", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let data = ole.data_object(&folder).unwrap();
        let copies = Rc::new(RefCell::new(Vec::new()));
        let sent = copies.clone();
        let consumed = Rc::new(Cell::new(false));
        let pending = Rc::new(PendingDrop {
            strip: Strip {
                x: -4,
                y: -20,
                w: 4,
                h: 100,
            },
            paths: RefCell::default(),
        });
        // This target never shows a window, generates input or sends data.
        let target: IDropTarget = Target {
            pending: Some(pending.clone()),
            consumed: consumed.clone(),
            window: HWND::default(),
            button_down: || true,
            tracking: Rc::default(),
            send: Box::new(move |paths, _| {
                sent.borrow_mut().push(paths);
                true
            }),
        }
        .into();
        let here = POINTL { x: -1, y: 30 };
        let past = POINTL { x: 0, y: 30 };
        let enter = || unsafe {
            let mut effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
            target
                .DragEnter(&data, MK_LBUTTON, here, &mut effect)
                .unwrap();
            assert_eq!(effect, DROPEFFECT_COPY);
        };
        let release = |point, mut effect| unsafe {
            target
                .Drop(&data, MODIFIERKEYS_FLAGS(0), point, &mut effect)
                .unwrap();
            effect
        };
        enter();
        assert!(copies.borrow().is_empty());
        unsafe { target.DragLeave().unwrap() };
        assert_eq!(release(here, DROPEFFECT_COPY), DROPEFFECT_NONE);
        enter();
        assert_eq!(release(past, DROPEFFECT_COPY), DROPEFFECT_NONE);
        enter();
        assert_eq!(release(here, DROPEFFECT_MOVE), DROPEFFECT_NONE);
        enter();
        pending.clear(); // timeout or a new layout
        assert_eq!(release(here, DROPEFFECT_COPY), DROPEFFECT_NONE);
        enter();
        assert!(copies.borrow().is_empty());
        assert_eq!(
            release(here, DROPEFFECT_COPY | DROPEFFECT_MOVE),
            DROPEFFECT_COPY
        );
        assert_eq!(release(here, DROPEFFECT_COPY), DROPEFFECT_NONE);
        assert_eq!(copies.borrow().len(), 1);
        assert_eq!(
            copies.borrow()[0][0].canonicalize().unwrap(),
            folder.canonicalize().unwrap()
        );
        std::fs::remove_dir(folder).unwrap();
    }
}
