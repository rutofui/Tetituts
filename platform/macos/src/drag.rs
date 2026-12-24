//! AppKit copy drag for an already published item, plus the separate
//! cross-screen file promise probe (WS-75).
//!
//! SPIKE WS-75 (aditif, BUKAN port produk; dipakai `examples/drag_probe.rs`):
//! - fungsi murni yang bisa diuji tanpa GUI/izin: [`names_match`], [`verify_delivery`],
//!   [`source_intact`], [`quartz_to_norm`], [`cocoa_to_quartz`], [`motion_steps`], laporan K-LAPORAN
//!   ([`Report`]);
//! - pembaca pasteboard drag ([`read_drag_pasteboard`], [`read_pasteboard`]): daftar URL berkas
//!   tanpa mengubah pasteboard;
//! - jendela bantu AppKit: [`DragSourceView`] (sumber drag file-promise) dan [`DropZoneView`]
//!   (tujuan drop di proses yang sama untuk uji otomatis).
//!
//! Semua bagian AppKit harus dipanggil di thread utama dengan `NSApplication` berjalan.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, ClassType, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingDestination, NSDraggingInfo,
    NSDraggingItem, NSDraggingSession, NSDraggingSource, NSEvent, NSEventModifierFlags,
    NSEventType, NSFilePromiseProvider, NSFilePromiseProviderDelegate, NSFilePromiseReceiver,
    NSPasteboard, NSPasteboardNameDrag, NSPasteboardURLReadingFileURLsOnlyKey, NSView, NSWorkspace,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSDictionary, NSError, NSNumber, NSObjectProtocol, NSOperationQueue,
    NSPoint, NSRect, NSSize, NSString, NSURL,
};
use serde::Serialize;
use std::cell::{Cell, RefCell};
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};
use tetituts::proto::MonitorInfo;

#[derive(Debug)]
pub struct Drag {
    main: MainThreadMarker,
}

define_class!(
    // SAFETY: the delegate has no mutable state or additional ivars.
    #[unsafe(super = objc2_foundation::NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "TetitutsReceivedItemSource"]
    struct CopySource;
    unsafe impl NSObjectProtocol for CopySource {}
    // SAFETY: matches the required NSDraggingSource selector.
    unsafe impl NSDraggingSource for CopySource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operation(&self, _: &NSDraggingSession, context: NSDraggingContext) -> NSDragOperation {
            if context == NSDraggingContext::OutsideApplication {
                NSDragOperation::Copy
            } else {
                NSDragOperation::None
            }
        }
    }
);

thread_local! {
    // AppKit may refer back to its delegate after beginDraggingSession returns.
    static COPY_SOURCE: std::cell::OnceCell<Retained<CopySource>> = const { std::cell::OnceCell::new() };
}

impl Drag {
    pub fn new() -> io::Result<Drag> {
        let main = MainThreadMarker::new()
            .ok_or_else(|| io::Error::other("AppKit requires the main thread"))?;
        Ok(Self { main })
    }

    pub fn copy(&self, path: &Path) -> io::Result<()> {
        let cancelled = || io::Error::from(io::ErrorKind::Interrupted);
        let app = NSApplication::sharedApplication(self.main);
        let window = app.keyWindow().ok_or_else(cancelled)?;
        let view = window.contentView().ok_or_else(cancelled)?;
        if !path.is_absolute() || NSEvent::pressedMouseButtons() & 1 == 0 {
            return Err(cancelled());
        }
        let name = NSString::from_str(path.to_str().ok_or(io::ErrorKind::InvalidInput)?);
        let url = NSURL::fileURLWithPath(&name);
        let item = NSDraggingItem::initWithPasteboardWriter(
            NSDraggingItem::alloc(),
            ProtocolObject::from_ref(&*url),
        );
        let pos = window.mouseLocationOutsideOfEventStream();
        let at = view.convertPoint_fromView(pos, None);
        let rect = NSRect::new(NSPoint::new(at.x - 20., at.y - 20.), NSSize::new(40., 40.));
        let icon = NSWorkspace::sharedWorkspace().iconForFile(&name);
        // SAFETY: NSImage is a supported dragging item representation.
        unsafe { item.setDraggingFrame_contents(rect, Some(&icon)) };
        // Package the current physical drag for AppKit without posting events.
        let timestamp = app.currentEvent().map_or(0., |e| e.timestamp());
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            NSEventType::LeftMouseDragged, pos, NSEventModifierFlags::empty(), timestamp,
            window.windowNumber(), None, 0, 1, 1.,
        ).ok_or_else(cancelled)?;
        if NSEvent::pressedMouseButtons() & 1 == 0 {
            return Err(cancelled());
        }
        COPY_SOURCE.with(|cell| {
            // SAFETY: NSObject's designated initializer, no ivars to initialize.
            let source =
                cell.get_or_init(|| unsafe { msg_send![CopySource::alloc(self.main), init] });
            let _session = view.beginDraggingSessionWithItems_event_source(
                &NSArray::from_slice(&[&*item]),
                &event,
                ProtocolObject::from_ref(&**source),
            );
        });
        Ok(())
    }
}

// ------------------------------------------------------------------ laporan K-LAPORAN

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pass,
    Fail,
    Skip,
}

#[derive(Clone, Debug, Serialize)]
pub struct Action {
    pub name: String,
    pub status: Status,
    pub detail: String,
}

/// Laporan uji-diri `{"version":1,"mode":…,"actions":[…]}` (docs/kontrak/laporan-uji-diri.md).
#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub version: u32,
    pub mode: String,
    pub actions: Vec<Action>,
}

impl Report {
    pub fn new(mode: &str) -> Report {
        Report {
            version: 1,
            mode: mode.to_string(),
            actions: Vec::new(),
        }
    }

    pub fn push(&mut self, name: &str, status: Status, detail: impl Into<String>) {
        self.actions.push(Action {
            name: name.to_string(),
            status,
            detail: detail.into(),
        });
    }

    pub fn count(&self, s: Status) -> usize {
        self.actions.iter().filter(|a| a.status == s).count()
    }

    /// 0 semua lulus; 1 ada fail; 4 tanpa fail tetapi ada skip atau tanpa aksi (tidak konklusif).
    pub fn exit_code(&self) -> i32 {
        if self.count(Status::Fail) > 0 {
            1
        } else if self.count(Status::Skip) > 0 || self.actions.is_empty() {
            4
        } else {
            0
        }
    }

    /// Tulis ke `<path>.tmp` lalu rename (atomik).
    pub fn write_atomic(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)
    }
}

// ------------------------------------------------------------------ fungsi murni

/// Himpunan nama berkas `got` sama dengan `expected` (urutan bebas). `expected` kosong = lolos.
pub fn names_match(expected: &[String], got: &[PathBuf]) -> Result<(), String> {
    if expected.is_empty() {
        return Ok(());
    }
    let mut want: Vec<&str> = expected.iter().map(String::as_str).collect();
    let mut have: Vec<String> = got
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    want.sort_unstable();
    have.sort_unstable();
    if want == have.iter().map(String::as_str).collect::<Vec<_>>() {
        Ok(())
    } else {
        Err(format!("File name {have:?} differs from expected {want:?}"))
    }
}

/// Berkas yang dijatuhkan ada, isinya `expected`, dan (bila `root` ada) berada di SUBFOLDER
/// `root` (bukan langsung di `root`, bukan di luarnya). Path diurai lewat `canonicalize`.
pub fn verify_delivery(
    root: Option<&Path>,
    delivered: &Path,
    expected: &[u8],
) -> Result<(), String> {
    let got = std::fs::read(delivered).map_err(|e| {
        format!(
            "Could not read destination file {}: {e}",
            delivered.display()
        )
    })?;
    if got != expected {
        return Err(format!(
            "The destination file {} has different contents ({} bytes, expected {})",
            delivered.display(),
            got.len(),
            expected.len()
        ));
    }
    if let Some(root) = root {
        let r = root
            .canonicalize()
            .map_err(|e| format!("Could not resolve the root {}: {e}", root.display()))?;
        let d = delivered.canonicalize().map_err(|e| {
            format!(
                "Could not resolve the destination {}: {e}",
                delivered.display()
            )
        })?;
        let rel = d
            .strip_prefix(&r)
            .map_err(|_| format!("{} is outside the root {}", d.display(), r.display()))?;
        if rel.components().count() < 2 {
            return Err(format!(
                "{} is directly under the root {} (expected a subfolder)",
                d.display(),
                r.display()
            ));
        }
    }
    Ok(())
}

/// Berkas sumber masih ada dengan isi semula.
pub fn source_intact(src: &Path, expected: &[u8]) -> Result<(), String> {
    match std::fs::read(src) {
        Ok(b) if b == expected => Ok(()),
        Ok(b) => Err(format!(
            "Source file {} changed ({} bytes)",
            src.display(),
            b.len()
        )),
        Err(e) => Err(format!(
            "Source {} is missing or unreadable: {e}",
            src.display()
        )),
    }
}

/// Titik global Quartz -> `MoveTo` ternormalisasi (0..=65535) pada monitor `m`; dijepit ke monitor.
/// Kebalikan `layout::denormalize` (galat <= 1 px).
pub fn quartz_to_norm(m: &MonitorInfo, x: f64, y: f64) -> (u16, u16) {
    let f = |off: f64, span: u32| -> u16 {
        if span <= 1 {
            return 0;
        }
        let last = f64::from(span - 1);
        (off.clamp(0.0, last) * 65535.0 / last).round() as u16
    };
    (f(x - f64::from(m.x), m.w), f(y - f64::from(m.y), m.h))
}

/// Titik Cocoa (asal kiri-bawah layar utama) -> Quartz (asal kiri-atas layar utama).
pub fn cocoa_to_quartz(main_height: f64, p: (f64, f64)) -> (f64, f64) {
    (p.0, main_height - p.1)
}

/// Delta bulat `Motion` dari `from` ke `to`, tiap langkah paling banyak `max_step` px per sumbu;
/// jumlahnya tepat `round(to) - round(from)` (tanpa drift pembulatan).
pub fn motion_steps(from: (f64, f64), to: (f64, f64), max_step: i32) -> Vec<(i32, i32)> {
    let dx = (to.0 - from.0).round() as i32;
    let dy = (to.1 - from.1).round() as i32;
    let max_step = max_step.max(1);
    let n = (dx.abs().max(dy.abs()) + max_step - 1) / max_step;
    let (mut px, mut py) = (0i32, 0i32);
    let mut out = Vec::new();
    for i in 1..=n {
        let tx = (f64::from(dx) * f64::from(i) / f64::from(n)).round() as i32;
        let ty = (f64::from(dy) * f64::from(i) / f64::from(n)).round() as i32;
        out.push((tx - px, ty - py));
        px = tx;
        py = ty;
    }
    out
}

/// Putusan pembatalan (Escape), HANYA dari keadaan yang diambil di dalam callback `ended` dan cap
/// waktu Escape; tidak bergantung pada animasi slide-back, pelepasan tombol, atau tick 20 ms.
/// Lulus bila: sesi berakhir, tombol kiri MASIH ditekan saat berakhir (`buttons_at_end & 1`;
/// bila sudah dilepas, sesi berakhir karena drop/lepas, bukan Escape), dan Escape tercatat:
/// cuplikan `esc` pada/sebelum akhir sesi (batas `esc == ended` dihitung SEBELUM akhir)
/// atau `esc_at_end == Some(true)`.
pub fn judge_cancel(
    esc: Option<std::time::Instant>,
    esc_at_end: Option<bool>,
    buttons_at_end: Option<usize>,
    ended: Option<std::time::Instant>,
) -> Result<String, String> {
    let Some(en) = ended else {
        return Err("The session did not end (endedAtPoint was not called)".into());
    };
    let ts = format!(
        "buttons_at_end={buttons_at_end:?}, escape_at_end={esc_at_end:?}, escape_sampled={}",
        esc.map_or("no".to_string(), |e| if e <= en {
            "before or at session end".into()
        } else {
            "after session end".into()
        })
    );
    match buttons_at_end {
        None => return Err(format!("Button state at session end was not recorded ({ts})")),
        Some(b) if b & 1 == 0 => {
            return Err(format!(
                "The left button was already released at session end, so Escape did not cancel the session ({ts})"
            ))
        }
        Some(_) => {}
    }
    let esc_seen = esc.is_some_and(|e| e <= en) || esc_at_end == Some(true);
    if !esc_seen {
        return Err(format!(
            "Escape was not recorded before or at session end ({ts})"
        ));
    }
    Ok(ts)
}

/// Escape (kVK_Escape = 53) sedang ditekan menurut keadaan sesi gabungan (tanpa izin).
pub fn escape_down() -> bool {
    // SAFETY: fungsi baca murni; 0 = kCGEventSourceStateCombinedSessionState.
    unsafe { CGEventSourceKeyState(0, 53) }
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
}

// ------------------------------------------------------------------ pembaca pasteboard

#[derive(Clone, Debug, Default)]
pub struct DragRead {
    pub change_count: isize,
    pub paths: Vec<PathBuf>,
    pub types: Vec<String>,
}

/// Membaca URL berkas dan tipe dari `pb`. Tidak mengubah pasteboard.
pub fn read_pasteboard(pb: &NSPasteboard) -> DragRead {
    let key: &NSString = unsafe { NSPasteboardURLReadingFileURLsOnlyKey };
    let yes = NSNumber::new_bool(true);
    // SAFETY: NSNumber adalah objek ObjC; hanya dipakai sebagai nilai opsi yang dikenal AppKit.
    let yes: Retained<AnyObject> = unsafe { Retained::cast_unchecked(yes) };
    let opts = NSDictionary::from_retained_objects(&[key], &[yes]);
    let classes = NSArray::from_slice(&[NSURL::class()]);
    // SAFETY: kelas NSURL mengimplementasikan NSPasteboardReading; opsi bertipe benar.
    let paths = unsafe { pb.readObjectsForClasses_options(&classes, Some(&opts)) }
        .map(|objs| {
            objs.iter()
                .filter_map(|o| o.downcast::<NSURL>().ok())
                .filter(|u| u.isFileURL())
                .filter_map(|u| u.path().map(|p| PathBuf::from(p.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let types = pb
        .types()
        .map(|t| t.iter().map(|s| s.to_string()).collect())
        .unwrap_or_default();
    DragRead {
        change_count: pb.changeCount(),
        paths,
        types,
    }
}

/// Pasteboard drag sistem (`NSPasteboardNameDrag`).
pub fn read_drag_pasteboard() -> DragRead {
    // SAFETY: konstanta global AppKit.
    let pb = NSPasteboard::pasteboardWithName(unsafe { NSPasteboardNameDrag });
    read_pasteboard(&pb)
}

// ------------------------------------------------------------------ sumber drag file-promise

/// Catatan peristiwa sesi drag sumber; ditulis dari callback AppKit (utas mana pun).
#[derive(Clone, Debug, Default)]
pub struct SourceLog {
    /// `draggingSession:willBeginAtPoint:` (koordinat layar Cocoa).
    pub begun_at: Option<(f64, f64)>,
    pub moved: u32,
    /// `draggingSession:endedAtPoint:operation:` -> (titik layar Cocoa, mask operasi mentah; 0 = batal/tanpa drop).
    pub ended: Option<((f64, f64), usize)>,
    /// Cap waktu monotonik callback `endedAtPoint` (untuk [`judge_cancel`]).
    pub ended_at: Option<std::time::Instant>,
    /// `NSEvent.pressedMouseButtons` diambil DI DALAM callback `endedAtPoint`.
    pub buttons_at_end: Option<usize>,
    /// Escape tertekan (`CGEventSourceKeyState`) diambil DI DALAM callback `endedAtPoint`.
    pub esc_at_end: Option<bool>,
    /// Berapa kali AppKit meminta promise ditulis.
    pub promise_calls: u32,
    pub written: Vec<PathBuf>,
    pub write_error: Option<String>,
}

pub type SharedSourceLog = Arc<Mutex<SourceLog>>;

struct PromiseIvars {
    source: PathBuf,
    file_name: String,
    log: SharedSourceLog,
    queue: Retained<NSOperationQueue>,
}

pub struct SourceIvars {
    promise: Retained<PromiseDelegate>,
    log: SharedSourceLog,
    down_at: Cell<Option<NSPoint>>,
    started: Cell<bool>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

define_class!(
    // SAFETY: NSView tidak punya syarat subclassing khusus; tipe ini tidak mengimplementasikan Drop.
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[name = "TetitutsDragSourceView"]
    #[ivars = SourceIvars]
    pub struct DragSourceView;

    unsafe impl NSObjectProtocol for DragSourceView {}

    impl DragSourceView {
        // SAFETY: tanda tangan sesuai NSView.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        // SAFETY: tanda tangan sesuai NSResponder.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.ivars().down_at.set(Some(event.locationInWindow()));
            self.ivars().started.set(false);
        }

        // SAFETY: tanda tangan sesuai NSResponder.
        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let iv = self.ivars();
            let Some(p0) = iv.down_at.get() else { return };
            if iv.started.get() {
                return;
            }
            let p = event.locationInWindow();
            if (p.x - p0.x).hypot(p.y - p0.y) < 3.0 {
                return;
            }
            iv.started.set(true);
            self.begin_session(event);
        }

        // SAFETY: tanda tangan sesuai NSResponder.
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            self.ivars().down_at.set(None);
        }
    }

    // SAFETY: metode protokol dengan tanda tangan sesuai.
    unsafe impl NSDraggingSource for DragSourceView {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn source_mask(&self, _s: &NSDraggingSession, _c: NSDraggingContext) -> NSDragOperation {
            NSDragOperation::Copy
        }

        #[unsafe(method(draggingSession:willBeginAtPoint:))]
        fn will_begin(&self, _s: &NSDraggingSession, p: NSPoint) {
            lock(&self.ivars().log).begun_at = Some((p.x, p.y));
        }

        #[unsafe(method(draggingSession:movedToPoint:))]
        fn moved(&self, _s: &NSDraggingSession, _p: NSPoint) {
            lock(&self.ivars().log).moved += 1;
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _s: &NSDraggingSession, p: NSPoint, op: NSDragOperation) {
            let buttons = NSEvent::pressedMouseButtons();
            let esc = escape_down();
            let mut l = lock(&self.ivars().log);
            l.buttons_at_end = Some(buttons);
            l.esc_at_end = Some(esc);
            l.ended = Some(((p.x, p.y), op.0));
            l.ended_at = Some(std::time::Instant::now());
        }
    }

);

// The operation queue may call the promise delegate away from the main
// thread. Never access NSView, mouse state or any other main-thread object.
define_class!(
    // SAFETY: NSObject has no additional initialization requirements.
    #[unsafe(super = objc2_foundation::NSObject)]
    #[name = "TetitutsPromiseDelegate"]
    #[ivars = PromiseIvars]
    struct PromiseDelegate;
    unsafe impl NSObjectProtocol for PromiseDelegate {}
    unsafe impl NSFilePromiseProviderDelegate for PromiseDelegate {
        #[unsafe(method_id(filePromiseProvider:fileNameForType:))]
        fn promise_name(&self, _p: &NSFilePromiseProvider, _t: &NSString) -> Retained<NSString> {
            NSString::from_str(&self.ivars().file_name)
        }

        #[unsafe(method(filePromiseProvider:writePromiseToURL:completionHandler:))]
        fn promise_write(
            &self,
            _p: &NSFilePromiseProvider,
            url: &NSURL,
            done: &block2::DynBlock<dyn Fn(*mut NSError)>,
        ) {
            let iv = self.ivars();
            let res = match url.path() {
                None => Err("The destination URL has no path".to_string()),
                Some(p) => {
                    let dest = PathBuf::from(p.to_string());
                    std::fs::copy(&iv.source, &dest)
                        .map(|_| dest)
                        .map_err(|e| e.to_string())
                }
            };
            let err: Option<Retained<NSError>> = {
                let mut log = lock(&iv.log);
                log.promise_calls += 1;
                match res {
                    Ok(dest) => {
                        log.written.push(dest);
                        None
                    }
                    Err(e) => {
                        log.write_error = Some(e);
                        // SAFETY: userInfo nil diizinkan.
                        Some(unsafe {
                            NSError::errorWithDomain_code_userInfo(
                                &NSString::from_str("local.tetituts.drag"),
                                1,
                                None,
                            )
                        })
                    }
                }
            };
            let ptr = err.as_ref().map_or(std::ptr::null_mut(), |e| {
                Retained::as_ptr(e) as *mut NSError
            });
            done.call((ptr,));
        }

        #[unsafe(method_id(operationQueueForFilePromiseProvider:))]
        fn promise_queue(&self, _p: &NSFilePromiseProvider) -> Retained<NSOperationQueue> {
            self.ivars().queue.clone()
        }
    }
);

impl DragSourceView {
    /// `source`: berkas yang disalin saat promise ditulis (sumber TIDAK pernah diubah);
    /// `file_name`: nama berkas yang dijanjikan.
    pub fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        source: PathBuf,
        file_name: String,
        log: SharedSourceLog,
    ) -> Retained<DragSourceView> {
        let delegate = PromiseDelegate::alloc().set_ivars(PromiseIvars {
            source,
            file_name,
            log: log.clone(),
            queue: NSOperationQueue::new(),
        });
        // SAFETY: NSObject designated initializer, ivars initialized above.
        let promise = unsafe { msg_send![super(delegate), init] };
        let this = Self::alloc(mtm).set_ivars(SourceIvars {
            promise,
            log,
            down_at: Cell::new(None),
            started: Cell::new(false),
        });
        // SAFETY: `initWithFrame:` adalah designated initializer NSView.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    /// Memulai sesi drag (dipanggil dari `mouseDragged:`; event harus event mouse nyata/injeksi).
    fn begin_session(&self, event: &NSEvent) {
        let mtm = self.mtm();
        let provider = NSFilePromiseProvider::initWithFileType_delegate(
            NSFilePromiseProvider::alloc(),
            &NSString::from_str("public.plain-text"),
            ProtocolObject::from_ref(&*self.ivars().promise),
        );
        let item = NSDraggingItem::initWithPasteboardWriter(
            NSDraggingItem::alloc(),
            ProtocolObject::from_ref(&*provider),
        );
        #[allow(deprecated)]
        // iconForContentType: butuh UTType (fitur tambahan); "txt" cukup untuk ikon seret.
        let icon = NSWorkspace::sharedWorkspace().iconForFileType(&NSString::from_str("txt"));
        icon.setSize(NSSize::new(64.0, 64.0));
        let at = self.convertPoint_fromView(event.locationInWindow(), None);
        let frame = NSRect::new(
            NSPoint::new(at.x - 32.0, at.y - 32.0),
            NSSize::new(64.0, 64.0),
        );
        let _ = mtm;
        // SAFETY: `contents` adalah NSImage, tipe yang didukung.
        unsafe { item.setDraggingFrame_contents(frame, Some(&icon)) };
        let items = NSArray::from_slice(&[&*item]);
        let _session = self.beginDraggingSessionWithItems_event_source(
            &items,
            event,
            ProtocolObject::from_ref(self),
        );
    }
}

// ------------------------------------------------------------------ tujuan drop (uji otomatis)

#[derive(Clone, Debug, Default)]
pub struct DropLog {
    pub entered: u32,
    pub performed: u32,
    pub delivered: Vec<PathBuf>,
    pub errors: Vec<String>,
}

pub type SharedDropLog = Arc<Mutex<DropLog>>;

pub struct DropIvars {
    dest: PathBuf,
    log: SharedDropLog,
    queue: Retained<NSOperationQueue>,
    keep: RefCell<Vec<Retained<NSFilePromiseReceiver>>>,
}

define_class!(
    // SAFETY: NSView tidak punya syarat subclassing khusus; tipe ini tidak mengimplementasikan Drop.
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[name = "TetitutsDropZoneView"]
    #[ivars = DropIvars]
    pub struct DropZoneView;

    unsafe impl NSObjectProtocol for DropZoneView {}

    // SAFETY: metode protokol dengan tanda tangan sesuai.
    unsafe impl NSDraggingDestination for DropZoneView {
        #[unsafe(method(draggingEntered:))]
        fn entered(&self, _s: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            lock(&self.ivars().log).entered += 1;
            NSDragOperation::Copy
        }

        #[unsafe(method(draggingUpdated:))]
        fn updated(&self, _s: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            NSDragOperation::Copy
        }

        #[unsafe(method(performDragOperation:))]
        fn perform(&self, s: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            self.receive(s)
        }
    }
);

impl DropZoneView {
    /// `dest`: folder tujuan penerimaan promise (harus ada).
    pub fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        dest: PathBuf,
        log: SharedDropLog,
    ) -> Retained<DropZoneView> {
        let this = Self::alloc(mtm).set_ivars(DropIvars {
            dest,
            log,
            queue: NSOperationQueue::new(),
            keep: RefCell::new(Vec::new()),
        });
        // SAFETY: `initWithFrame:` adalah designated initializer NSView.
        let view: Retained<DropZoneView> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.registerForDraggedTypes(&NSFilePromiseReceiver::readableDraggedTypes());
        view
    }

    fn receive(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
        let iv = self.ivars();
        lock(&iv.log).performed += 1;
        let classes = NSArray::from_slice(&[NSFilePromiseReceiver::class()]);
        // SAFETY: NSFilePromiseReceiver mengimplementasikan NSPasteboardReading.
        let objs = unsafe {
            info.draggingPasteboard()
                .readObjectsForClasses_options(&classes, None)
        };
        let Some(objs) = objs else {
            lock(&iv.log)
                .errors
                .push("The pasteboard contains no file promise".into());
            return false;
        };
        let dest = NSURL::fileURLWithPath_isDirectory(
            &NSString::from_str(&iv.dest.to_string_lossy()),
            true,
        );
        let mut any = false;
        for o in objs.iter() {
            let Ok(r) = o.downcast::<NSFilePromiseReceiver>() else {
                continue;
            };
            any = true;
            let log = Arc::clone(&iv.log);
            let reader = block2::RcBlock::new(move |url: NonNull<NSURL>, err: *mut NSError| {
                // SAFETY: AppKit memberi URL sah; `err` boleh null.
                let url = unsafe { url.as_ref() };
                let mut l = lock(&log);
                match unsafe { err.as_ref() } {
                    Some(e) => l.errors.push(e.localizedDescription().to_string()),
                    None => {
                        if let Some(p) = url.path() {
                            l.delivered.push(PathBuf::from(p.to_string()));
                        }
                    }
                }
            });
            let opts: Retained<NSDictionary> = NSDictionary::new();
            // SAFETY: opsi kosong; antrean pribadi menjalankan `reader` di utas lain (log bermutex).
            unsafe {
                r.receivePromisedFilesAtDestination_options_operationQueue_reader(
                    &dest, &opts, &iv.queue, &reader,
                )
            };
            iv.keep.borrow_mut().push(r);
        }
        any
    }
}

// ------------------------------------------------------------------ tes (tanpa GUI/izin)

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_app_kit::{NSPasteboardItem, NSPasteboardTypeFileURL};
    use tetituts::layout::denormalize;

    #[test]
    fn appkit_drag_is_never_started_on_a_worker_thread() {
        assert!(std::thread::spawn(|| Drag::new().is_err()).join().unwrap());
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "tetituts-drag-test-{}-{tag}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn report_json_shape_and_exit_codes() {
        let mut r = Report::new("read");
        assert_eq!(r.exit_code(), 4, "tanpa aksi = tidak konklusif");
        r.push("read-01", Status::Pass, "ok");
        assert_eq!(r.exit_code(), 0);
        r.push("read-02", Status::Skip, "izin");
        assert_eq!(r.exit_code(), 4);
        r.push("read-03", Status::Fail, "x");
        assert_eq!(r.exit_code(), 1);
        let v: serde_json::Value = serde_json::to_value(&r).unwrap();
        assert_eq!(v["version"], 1);
        assert_eq!(v["mode"], "read");
        assert_eq!(v["actions"][0]["status"], "pass");
        assert_eq!(v["actions"][1]["status"], "skip");
        assert_eq!(v["actions"][2]["status"], "fail");
        assert_eq!(v["actions"][2]["name"], "read-03");
    }

    #[test]
    fn report_write_is_atomic_and_leaves_no_tmp() {
        let d = scratch("report");
        let p = d.join("r.json");
        let mut r = Report::new("promise");
        r.push("promise-01", Status::Pass, "d");
        r.write_atomic(&p).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(v["actions"][0]["name"], "promise-01");
        assert!(!d.join("r.json.tmp").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn names_match_ignores_order_and_dirs() {
        let got = vec![PathBuf::from("/x/b.txt"), PathBuf::from("/y/a.txt")];
        assert!(names_match(&["a.txt".into(), "b.txt".into()], &got).is_ok());
        assert!(names_match(&[], &got).is_ok());
        assert!(names_match(&["a.txt".into()], &got).is_err());
        assert!(names_match(&["a.txt".into(), "c.txt".into()], &got).is_err());
    }

    #[test]
    fn verify_delivery_requires_subfolder_and_content() {
        let root = scratch("deliver");
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let ok = sub.join("f.txt");
        std::fs::write(&ok, b"isi").unwrap();
        let direct = root.join("g.txt");
        std::fs::write(&direct, b"isi").unwrap();
        assert!(verify_delivery(Some(&root), &ok, b"isi").is_ok());
        assert!(verify_delivery(None, &direct, b"isi").is_ok());
        let e = verify_delivery(Some(&root), &direct, b"isi").unwrap_err();
        assert!(e.contains("expected a subfolder"), "{e}");
        assert!(verify_delivery(Some(&root), &ok, b"lain")
            .unwrap_err()
            .contains("different contents"));
        let other = scratch("elsewhere");
        let out = other.join("sub").join("h.txt");
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        std::fs::write(&out, b"isi").unwrap();
        assert!(verify_delivery(Some(&root), &out, b"isi")
            .unwrap_err()
            .contains("outside the root"));
        assert!(verify_delivery(Some(&root), &sub.join("nope"), b"isi").is_err());
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(other).unwrap();
    }

    #[test]
    fn source_intact_detects_change_and_loss() {
        let d = scratch("src");
        let f = d.join("s.txt");
        std::fs::write(&f, b"a").unwrap();
        assert!(source_intact(&f, b"a").is_ok());
        assert!(source_intact(&f, b"b").is_err());
        std::fs::remove_file(&f).unwrap();
        assert!(source_intact(&f, b"a").is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn quartz_norm_roundtrips_within_one_pixel() {
        let m = MonitorInfo {
            id: "m".into(),
            x: -1440,
            y: 120,
            w: 1440,
            h: 900,
            scale_milli: 2000,
            primary: false,
        };
        for (px, py) in [(0, 0), (1439, 899), (720, 450), (3, 777), (-1, 5000)] {
            let (nx, ny) = quartz_to_norm(&m, f64::from(m.x + px), f64::from(m.y + py));
            let bx = m.x + denormalize(nx, m.w);
            let by = m.y + denormalize(ny, m.h);
            let ex = f64::from(px.clamp(0, 1439));
            let ey = f64::from(py.clamp(0, 899));
            assert!((f64::from(bx - m.x) - ex).abs() <= 1.0, "x {px}");
            assert!((f64::from(by - m.y) - ey).abs() <= 1.0, "y {py}");
        }
    }

    #[test]
    fn judge_cancel_rule() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        // Escape dicuplik sebelum akhir, tombol masih ditekan: lulus.
        assert!(judge_cancel(Some(at(100)), None, Some(1), Some(at(150))).is_ok());
        // Escape hanya terlihat di dalam callback: lulus.
        assert!(judge_cancel(None, Some(true), Some(1), Some(at(150))).is_ok());
        // Batas esc == ended dihitung SEBELUM akhir (mengunci `e <= en`).
        assert!(judge_cancel(Some(at(150)), Some(false), Some(1), Some(at(150))).is_ok());
        assert!(judge_cancel(Some(at(151)), Some(false), Some(1), Some(at(150))).is_err());
        // Tombol sudah dilepas saat berakhir: gagal walau Escape tercatat.
        let e = judge_cancel(Some(at(100)), Some(true), Some(0), Some(at(150))).unwrap_err();
        assert!(e.contains("already released"), "{e}");
        assert!(judge_cancel(Some(at(100)), Some(true), Some(2), Some(at(150))).is_err());
        assert!(judge_cancel(Some(at(100)), Some(true), None, Some(at(150))).is_err());
        // Escape tak tercatat: gagal.
        let e = judge_cancel(None, Some(false), Some(1), Some(at(150))).unwrap_err();
        assert!(e.contains("Escape was not recorded"), "{e}");
        assert!(judge_cancel(None, None, Some(1), Some(at(150))).is_err());
        // Sesi tak berakhir: gagal.
        assert!(judge_cancel(Some(at(100)), Some(true), Some(1), None).is_err());
    }

    #[test]
    fn cocoa_quartz_flips_y() {
        assert_eq!(cocoa_to_quartz(900.0, (10.0, 100.0)), (10.0, 800.0));
    }

    #[test]
    fn motion_steps_sum_exactly_and_respect_max() {
        for (from, to) in [
            ((100.0, 100.0), (400.0, 250.0)),
            ((400.4, 250.6), (100.0, 100.0)),
            ((5.0, 5.0), (5.0, 5.0)),
            ((0.0, 0.0), (3.0, -1.0)),
        ] {
            let steps = motion_steps(from, to, 12);
            let sx: i32 = steps.iter().map(|s| s.0).sum();
            let sy: i32 = steps.iter().map(|s| s.1).sum();
            assert_eq!(sx, (to.0 - from.0).round() as i32);
            assert_eq!(sy, (to.1 - from.1).round() as i32);
            assert!(
                steps.iter().all(|s| s.0.abs() <= 12 && s.1.abs() <= 12),
                "{steps:?}"
            );
        }
        assert!(motion_steps((1.0, 1.0), (1.0, 1.0), 12).is_empty());
    }

    /// Pasteboard bernama unik (bukan pasteboard umum/drag): jalur pembaca daftar berkas.
    #[test]
    fn read_pasteboard_lists_file_urls_without_modifying_it() {
        let d = scratch("pb");
        let files: Vec<PathBuf> = ["a.txt", "b b.txt"]
            .iter()
            .map(|n| {
                let p = d.join(n);
                std::fs::write(&p, b"x").unwrap();
                p
            })
            .collect();
        let pb = NSPasteboard::pasteboardWithUniqueName();
        pb.clearContents();
        let items: Vec<Retained<NSPasteboardItem>> = files
            .iter()
            .map(|p| {
                let url = NSURL::fileURLWithPath(&NSString::from_str(p.to_str().unwrap()));
                let item = NSPasteboardItem::new();
                assert!(
                    item.setString_forType(&url.absoluteString().unwrap(), unsafe {
                        NSPasteboardTypeFileURL
                    })
                );
                item
            })
            .collect();
        let objs: Vec<_> = items
            .iter()
            .map(|i| ProtocolObject::from_ref(&**i))
            .collect();
        assert!(pb.writeObjects(&NSArray::from_slice(&objs)));
        let before = pb.changeCount();
        let r1 = read_pasteboard(&pb);
        let r2 = read_pasteboard(&pb);
        assert_eq!(r1.change_count, before, "membaca tidak mengubah pasteboard");
        assert_eq!(r2.change_count, before);
        let canon = |v: &[PathBuf]| -> Vec<PathBuf> {
            let mut c: Vec<_> = v.iter().map(|p| p.canonicalize().unwrap()).collect();
            c.sort();
            c
        };
        assert_eq!(canon(&r1.paths), canon(&files));
        assert!(
            r1.types.iter().any(|t| t == "public.file-url"),
            "{:?}",
            r1.types
        );
        assert!(names_match(&["a.txt".into(), "b b.txt".into()], &r1.paths).is_ok());
        let () = unsafe { msg_send![&*pb, releaseGlobally] };
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn empty_pasteboard_reads_no_files() {
        let pb = NSPasteboard::pasteboardWithUniqueName();
        pb.clearContents();
        assert!(read_pasteboard(&pb).paths.is_empty());
        let () = unsafe { msg_send![&*pb, releaseGlobally] };
    }
}
