//! AppKit owns every view and port on the main thread. No synchronous engine
//! calls or file transfers on that thread.
use super::{Edge, Gesture, Phase, Strip};
use crate::{
    capture::FileMotion,
    drag::read_pasteboard,
    folder_drop::{main_thread, panel},
    monitors,
};
use objc2::{
    define_class, msg_send, rc::Retained, runtime::ProtocolObject, DefinedClass, MainThreadOnly,
};
use objc2_app_kit::{
    NSColor, NSDragOperation, NSDraggingDestination, NSDraggingInfo, NSEvent, NSPanel,
    NSPasteboardTypeFileURL, NSView,
};
use objc2_foundation::{MainThreadMarker, NSArray, NSObjectProtocol, NSPoint, NSRect, NSSize};
use std::{
    cell::{Cell, RefCell},
    io,
    path::PathBuf,
    rc::Rc,
    sync::{
        mpsc::{Receiver, RecvTimeoutError},
        Arc,
    },
    time::{Duration, Instant},
};

type Touch = Box<dyn Fn(Vec<PathBuf>, Arc<Gesture>) -> bool>;
type Info = ProtocolObject<dyn NSDraggingInfo>;
struct Target {
    strip: Strip,
    primary_h: f64,
    cover: NSRect,
    touch: Touch,
    consumed: Rc<Cell<bool>>,
    sequence: Cell<Option<isize>>,
    motion: RefCell<Option<FileMotion>>,
}
impl Target {
    fn accepts(&self, s: &Info) -> bool {
        self.sequence.get() == Some(s.draggingSequenceNumber())
            && s.draggingSourceOperationMask()
                .contains(NSDragOperation::Copy)
    }
    fn finish(&self, commit: bool) {
        self.sequence.set(None);
        if let Some(m) = self.motion.take() {
            m.finish(if commit {
                Phase::Released
            } else {
                Phase::Cancelled
            });
        }
    }
}

define_class!(
    // SAFETY: NSView callbacks run on the main thread, including teardown.
    #[unsafe(super=NSView)]
    #[thread_kind=MainThreadOnly]
    #[name = "TetitutsFinderEdge"]
    #[ivars=Target]
    struct EdgeView;
    unsafe impl NSObjectProtocol for EdgeView {}
    unsafe impl NSDraggingDestination for EdgeView {
        #[unsafe(method(draggingEntered:))]
        fn entered(&self, s: &Info) -> NSDragOperation {
            let target = self.ivars();
            if target.accepts(s) {
                return NSDragOperation::Copy;
            }
            if target.consumed.get()
                || NSEvent::pressedMouseButtons() & 1 == 0
                || !s
                    .draggingSourceOperationMask()
                    .contains(NSDragOperation::Copy)
            {
                return NSDragOperation::empty();
            }
            let Some(window) = self.window() else {
                return NSDragOperation::empty();
            };
            let pos = window.convertPointToScreen(s.draggingLocation());
            let (x, y) = (pos.x, target.primary_h - pos.y);
            if !target.strip.near(x, y, 1.) {
                return NSDragOperation::empty();
            }
            let pb = s.draggingPasteboard();
            let count = pb.pasteboardItems().map_or(0, |items| items.len());
            if !(1..=10000).contains(&count) {
                return NSDragOperation::empty();
            }
            let selection = read_pasteboard(&pb);
            if selection.paths.len() != count
                || !selection.paths.iter().all(|p| p.is_absolute())
                || pb.changeCount() != selection.change_count
                || NSEvent::pressedMouseButtons() & 1 == 0
                || target.consumed.replace(true)
            {
                return NSDragOperation::empty();
            }
            let gesture = Arc::new(Gesture::new(target.strip.along(x, y)));
            let motion = FileMotion::start(gesture.clone(), self.mtm());
            if motion.is_none() {
                gesture.end(Phase::Unavailable);
            }
            if !(target.touch)(selection.paths, gesture) || motion.is_none() {
                return NSDragOperation::empty();
            }
            target.motion.replace(motion);
            target.sequence.set(Some(s.draggingSequenceNumber()));
            // The real pointer stays on the origin Mac. Keep Finder's
            // remaining drag over this copy-only target until button-up.
            window.setAlphaValue(0.04);
            window.setFrame_display(target.cover, true);
            NSDragOperation::Copy
        }
        #[unsafe(method(draggingUpdated:))]
        fn updated(&self, s: &Info) -> NSDragOperation {
            if self.ivars().accepts(s) {
                NSDragOperation::Copy
            } else {
                NSDragOperation::empty()
            }
        }
        #[unsafe(method(draggingExited:))]
        fn exited(&self, _: Option<&Info>) {
            self.ivars().finish(false);
        }
        #[unsafe(method(prepareForDragOperation:))]
        fn prepare(&self, s: &Info) -> bool {
            self.ivars().accepts(s)
        }
        #[unsafe(method(performDragOperation:))]
        fn perform(&self, s: &Info) -> bool {
            let ok = self.ivars().accepts(s);
            self.ivars().finish(ok);
            ok
        }
        #[unsafe(method(draggingEnded:))]
        fn ended(&self, _: &Info) {
            self.ivars().finish(false);
        }
    }
);

struct Window {
    view: Retained<EdgeView>,
    panel: Retained<NSPanel>,
}
impl Window {
    fn new(mtm: MainThreadMarker, target: Target) -> Self {
        let s = target.strip;
        let rect = NSRect::new(
            NSPoint::new(s.x, s.cocoa_y(target.primary_h)),
            NSSize::new(s.w, s.h),
        );
        let win = panel(mtm, rect);
        win.setBackgroundColor(Some(&NSColor::systemBlueColor()));
        win.setAlphaValue(0.35);
        let this = EdgeView::alloc(mtm).set_ivars(target);
        let frame = NSRect::new(NSPoint::new(0., 0.), rect.size);
        // SAFETY: NSView's designated initializer and public file URL type.
        let view: Retained<EdgeView> = unsafe { msg_send![super(this),initWithFrame:frame] };
        view.registerForDraggedTypes(&NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }]));
        win.setContentView(Some(&view));
        Self { view, panel: win }
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        self.view.ivars().finish(false);
        self.panel.orderOut(None);
    }
}

#[derive(Default)]
struct Source {
    windows: Vec<Window>,
    consumed: Rc<Cell<bool>>,
    primary_h: f64,
    down: bool,
    up_at: Option<Instant>,
}
thread_local! {
    static SOURCE:RefCell<Source>=RefCell::new(Source::default());
}

impl Source {
    fn configure<T: Clone + 'static>(
        &mut self,
        mtm: MainThreadMarker,
        edges: Vec<Edge<T>>,
        touch: Arc<impl Fn(T, Vec<PathBuf>, Option<Arc<Gesture>>) -> bool + 'static>,
    ) {
        self.windows.clear();
        self.up_at = None;
        self.down = NSEvent::pressedMouseButtons() & 1 != 0;
        self.consumed.set(self.down);
        if edges.is_empty() {
            return;
        }
        let Ok(displays) = monitors::snapshot() else {
            return;
        };
        let Some(primary) = displays.iter().find(|d| d.primary) else {
            return;
        };
        self.primary_h = f64::from(primary.h);
        let mut bound = [0., 0., 0., 0.0_f64];
        for d in &displays {
            let (x, y) = (f64::from(d.x), f64::from(d.y));
            bound[0] = bound[0].min(x);
            bound[1] = bound[1].min(y);
            bound[2] = bound[2].max(x + f64::from(d.w));
            bound[3] = bound[3].max(y + f64::from(d.h));
        }
        let cover = NSRect::new(
            NSPoint::new(bound[0], self.primary_h - bound[3]),
            NSSize::new(bound[2] - bound[0], bound[3] - bound[1]),
        );
        for edge in edges {
            if !edge.continuous || !displays.contains(&edge.monitor) {
                continue;
            }
            let Some(strip) = Strip::new(&edge.monitor, edge.side, edge.start, edge.end) else {
                continue;
            };
            let cb = touch.clone();
            let send =
                Box::new(move |paths, gesture| cb(edge.binding.clone(), paths, Some(gesture)));
            self.windows.push(Window::new(
                mtm,
                Target {
                    strip,
                    primary_h: self.primary_h,
                    cover,
                    touch: send,
                    consumed: self.consumed.clone(),
                    sequence: Cell::default(),
                    motion: RefCell::default(),
                },
            ));
        }
    }
    fn tick(&mut self) {
        let pressed = NSEvent::pressedMouseButtons() & 1 != 0;
        if !pressed && self.down {
            // Give AppKit time to deliver performDragOperation. Button state
            // alone is never sufficient to authorize a drop.
            if self
                .windows
                .iter()
                .any(|w| w.view.ivars().sequence.get().is_some())
                && self.up_at.get_or_insert_with(Instant::now).elapsed()
                    < Duration::from_millis(400)
            {
                return;
            }
            for w in &self.windows {
                let t = w.view.ivars();
                t.finish(false);
                w.panel.orderOut(None);
                let s = t.strip;
                w.panel.setFrame_display(
                    NSRect::new(
                        NSPoint::new(s.x, s.cocoa_y(self.primary_h)),
                        NSSize::new(s.w, s.h),
                    ),
                    false,
                );
                w.panel.setAlphaValue(0.35);
            }
            self.up_at = None;
            self.consumed.set(false);
        }
        self.down = pressed;
        if !pressed || self.consumed.get() {
            return;
        }
        let pos = NSEvent::mouseLocation();
        for w in &self.windows {
            let s = w.view.ivars().strip;
            if s.near(pos.x, self.primary_h - pos.y, 100.) && !w.panel.isVisible() {
                w.panel.orderFrontRegardless();
            }
        }
    }
}

pub fn run<T: Clone + Send + 'static>(
    updates: Receiver<Vec<Edge<T>>>,
    touch: impl Fn(T, Vec<PathBuf>, Option<Arc<Gesture>>) -> bool + Send + Sync + 'static,
) -> io::Result<()> {
    let touch = Arc::new(touch);
    let mut enabled = false;
    loop {
        let update = if enabled {
            updates.recv_timeout(Duration::from_millis(16))
        } else {
            updates.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match update {
            Ok(mut edges) => {
                for newer in updates.try_iter() {
                    edges = newer;
                }
                enabled = !edges.is_empty();
                main_thread(|mtm| {
                    SOURCE.with(|s| s.borrow_mut().configure(mtm, edges, touch.clone()))
                });
            }
            Err(RecvTimeoutError::Timeout) => {
                main_thread(|_| SOURCE.with(|s| s.borrow_mut().tick()))
            }
            Err(RecvTimeoutError::Disconnected) => {
                main_thread(|_| SOURCE.with(|s| *s.borrow_mut() = Source::default()));
                return Ok(());
            }
        }
    }
}
