//! Injeksi input macOS (sisi tujuan): `Input` K-1 -> event Quartz (`CGEventPost`).
//! Disalin dari `desktop/src/macos_input.rs` lalu dibungkus sebagai `InputSink`; WS-20
//! menambahkan pointer absolut, kursor virtual, hitungan klik, faktor scroll terukur dan
//! pengulangan tuts.
//!
//! KONSTRUKTOR BEKU: `inject::Sink::arm() -> io::Result<Sink>`
//! (impl `tetituts::ports::InputSink`; `PermissionDenied` bila posting event tidak
//! diizinkan OS). Tanda tangan tidak boleh berubah.
//!
//! Aturan:
//! - `arm` adalah batas otorisasi lokal eksplisit; tidak pernah memunculkan dialog izin
//!   (hanya `CGPreflightPostEventAccess`). Pemanggil memvalidasi lease sebelum tiap
//!   `dispatch`, membatalkannya sebelum pembersihan, dan mencoba ulang pelepasan yang gagal
//!   (`cleanup_pending`/`finish_cleanup`).
//! - Semua event (termasuk ulangan tuts) diberi `keymap::TAG` agar `capture` mengabaikan
//!   event buatan sendiri.
//! - `MoveTo{monitor,x,y}`: `monitor` = indeks pada daftar `set_monitors`; `MonitorInfo.id` =
//!   UUID layar -> `display::display_for` -> `CGDisplayBounds` (titik global Quartz,
//!   asal kiri-atas layar utama). `layout::denormalize` memetakan 0..=65535 ke 0..=lebar-1,
//!   jadi 65535 = piksel terakhir DI DALAM layar. Indeks/UUID/layar tak dikenal -> `Ok` +
//!   `unsupported_count`. `caps().pointer_absolute = true`.
//! - `Motion`: kursor virtual (posisi internal) + jepit ke GABUNGAN layar (titik terdekat di
//!   gabungan persegi). Posisi virtual dipercaya selama event terakhir < `TRUST_WINDOW` (posting
//!   Quartz asinkron: membaca ulang posisi Quartz saat event sebelumnya masih antre membuat
//!   delta hilang); setelah diam lebih lama, atau bila posisi Quartz menyimpang > `SYNC_TOL`
//!   (pengguna/aplikasi lain menggeser kursor), posisi disinkronkan dari Quartz. Field
//!   `kCGMouseEventDeltaX/Y` diisi delta mentah; jenis event `*MouseDragged` saat tombol
//!   ditahan, `MouseMoved` bila tidak. Hasil probe KT-1 (H5: posting saat kursor terlepas dari
//!   mouse) TIDAK ditangani di sini: tidak ada `CGWarpMouseCursorPosition`.
//! - Klik ganda/tiga kali: mesin status murni `Clicks` (selang `NSEvent.doubleClickInterval`,
//!   ambang `CLICK_SLOP` titik, tombol sama) -> `kCGMouseEventClickState` pada Down dan Up.
//! - `Scroll` K-1 dalam 1/120 takik (positif horizontal = kiri, vertikal = atas) = konvensi
//!   sumbu Quartz (wheel1 positif = atas, wheel2 positif = kiri) jadi diteruskan tanpa membalik
//!   tanda. Satuan PIKSEL Quartz (`kCGScrollEventUnitPixel` = 0, kecocokan-port.md) dengan
//!   faktor `PX_PER_NOTCH`, TERUKUR (lihat konstanta); sisa < 1 px dibawa di akumulator
//!   (dibuang di `finish_cleanup`).
//! - Pengulangan tuts (KT-7 R1: macOS tidak mengulang event hasil posting): `repeat::Driver`
//!   membangkitkan keyDown berulang (autorepeat = 1, bertanda TAG) selama tuts non-modifier
//!   ditahan; berhenti pada `Up`, `finish_cleanup`, galat posting, dan `Drop` (utas di-join).
//! - F-5: kontrol/tuts/tombol yang tidak dipetakan dan `MoveTo` tak terselesaikan ->
//!   `Ok(())` + `unsupported_count`; HID usage tuts yang belum dipetakan dilaporkan lewat
//!   `Sink::unmapped_usages`. `Err` hanya bila penyerahan ke OS gagal / izin hilang.
//! - Posting Quartz asinkron dan tidak bisa memastikan penerimaan aplikasi.
//! - Tambahan aditif (mode pointer bersama): `pointer()` = kursor virtual (floor), bukan
//!   posisi Quartz (posting asinkron); selama mode itu aktif (`LOCAL_MODS`) event mouse/gulir
//!   juga membawa modifier FISIK lokal (`CGEventSourceFlagsState(HIDSystemState)`) supaya
//!   Shift/Cmd di keyboard Mac ini berlaku untuk klik dari mouse jarak jauh. Event tuts tetap
//!   hanya memakai modifier sesi jarak jauh.

use crate::keymap::{self, TAG};
use crate::repeat::{self, Driver, RepeatTiming};
use std::collections::BTreeSet;
use std::ffi::c_void;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tetituts::layout::denormalize;
use tetituts::lease::{Control, Input};
use tetituts::ports::{InputSink, SinkCaps};
use tetituts::proto::MonitorInfo;

type Event = *mut c_void;
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Point {
    x: f64,
    y: f64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct CgSize {
    w: f64,
    h: f64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct CgRect {
    origin: Point,
    size: CgSize,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightPostEventAccess() -> bool;
    fn CGEventCreate(source: *const c_void) -> Event;
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> Event;
    fn CGEventCreateMouseEvent(
        source: *const c_void,
        kind: u32,
        point: Point,
        button: u32,
    ) -> Event;
    // `wheel1` adalah parameter BERNAMA (varargs baru mulai di `wheel2`). Mendeklarasikannya
    // variadik (kode WS-01) menaruh `wheel1` di tumpukan dan Quartz membaca sampah.
    fn CGEventCreateScrollWheelEvent(
        source: *const c_void,
        units: u32,
        count: u32,
        wheel1: i32,
        ...
    ) -> Event;
    fn CGEventGetLocation(event: Event) -> Point;
    fn CGEventGetFlags(event: Event) -> u64;
    fn CGEventGetIntegerValueField(event: Event, field: u32) -> i64;
    fn CGEventSetIntegerValueField(event: Event, field: u32, value: i64);
    fn CGEventSetFlags(event: Event, flags: u64);
    fn CGEventPost(tap: u32, event: Event);
    fn CGDisplayBounds(display: u32) -> CgRect;
    fn CGEventSourceFlagsState(state: i32) -> u64;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(value: *const c_void);
}

// Field `CGEventField` yang dipakai.
const F_CLICK_STATE: u32 = 1; // kCGMouseEventClickState
const F_DELTA_X: u32 = 4; // kCGMouseEventDeltaX
const F_DELTA_Y: u32 = 5; // kCGMouseEventDeltaY
const F_AUTOREPEAT: u32 = 8; // kCGKeyboardEventAutorepeat
const F_USER_DATA: u32 = 42; // kCGEventSourceUserData
const F_POINT_DELTA_1: u32 = 96; // kCGScrollWheelEventPointDeltaAxis1
const F_POINT_DELTA_2: u32 = 97; // kCGScrollWheelEventPointDeltaAxis2

/// Izin posting saat ini, tanpa meminta atau memunculkan dialog.
pub fn can_post() -> bool {
    unsafe { CGPreflightPostEventAccess() }
}

/// Persegi layar dalam titik global Quartz.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

fn display_bounds(id: u32) -> Rect {
    // SAFETY: fungsi murni tanpa efek samping; id tak dikenal memberi persegi kosong.
    let r = unsafe { CGDisplayBounds(id) };
    Rect {
        x: r.origin.x,
        y: r.origin.y,
        w: r.size.w,
        h: r.size.h,
    }
}

/// Persegi semua layar online (tanpa yang kosong).
fn os_rects() -> Vec<Rect> {
    crate::display::online_displays()
        .unwrap_or_default()
        .into_iter()
        .map(display_bounds)
        .filter(|r| r.w >= 1.0 && r.h >= 1.0)
        .collect()
}

/// Batas layar untuk `MonitorInfo.id` (UUID layar) atau `None` bila tidak dikenal.
fn os_bounds(uuid: &str) -> Option<Rect> {
    crate::display::display_for(uuid)
        .map(display_bounds)
        .filter(|r| r.w >= 1.0 && r.h >= 1.0)
}

/// Semua bit modifier (umum + sisi) yang dikelola sink.
fn modifier_mask() -> u64 {
    keymap::MODIFIERS
        .iter()
        .fold(0, |mask, (group, bit)| mask | group | bit)
}

/// Mode pointer bersama aktif di proses ini; ditulis `capture::Control::set_hide_cursor`, mati
/// saat sumber berhenti. Selama mati, event mouse/gulir persis seperti dulu (tanpa modifier lokal).
// ponytail: saklar global proses karena sink tidak tahu lease mana yang "shared"; jadikan
// metode port per-lease bila sesi klasik dan bersama harus dibedakan dalam satu proses.
pub(crate) static LOCAL_MODS: AtomicBool = AtomicBool::new(false);

/// Modifier yang secara fisik tertahan di keyboard Mac ini (0 di luar mode pointer bersama).
pub(crate) fn os_local_mods() -> u64 {
    if !LOCAL_MODS.load(Ordering::Acquire) {
        return 0;
    }
    // SAFETY: pembacaan keadaan tanpa penunjuk; 1 = kCGEventSourceStateHIDSystemState.
    unsafe { CGEventSourceFlagsState(1) & modifier_mask() }
}

/// Posisi kursor Quartz saat ini (titik global).
fn os_location() -> io::Result<Point> {
    // SAFETY: event dibuat dan dilepas di sini.
    unsafe {
        let event = CGEventCreate(std::ptr::null());
        if event.is_null() {
            return Err(io::Error::other("CGEventCreate failed"));
        }
        let point = CGEventGetLocation(event);
        CFRelease(event);
        Ok(point)
    }
}

// ------------------------------------------------------------------ geometri murni

/// Titik terdekat di GABUNGAN persegi (piksel terakhir tiap persegi = `x + w - 1`). Tanpa
/// persegi (mis. Mac tanpa layar) titik dikembalikan apa adanya.
fn clamp_to_union(p: Point, rects: &[Rect]) -> Point {
    let mut best: Option<(f64, Point)> = None;
    for r in rects {
        let q = Point {
            x: p.x.clamp(r.x, (r.x + r.w - 1.0).max(r.x)),
            y: p.y.clamp(r.y, (r.y + r.h - 1.0).max(r.y)),
        };
        let d = (q.x - p.x).powi(2) + (q.y - p.y).powi(2);
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, q));
        }
    }
    best.map_or(p, |(_, q)| q)
}

/// `MoveTo` -> titik global. `None` bila indeks, UUID, atau layar tidak dikenal.
fn move_target(
    monitors: &[MonitorInfo],
    monitor: u16,
    x: u16,
    y: u16,
    bounds: impl Fn(&str) -> Option<Rect>,
) -> Option<Point> {
    let r = bounds(&monitors.get(usize::from(monitor))?.id)?;
    let (w, h) = (r.w.round() as u32, r.h.round() as u32);
    if w == 0 || h == 0 {
        return None;
    }
    Some(Point {
        x: r.x + f64::from(denormalize(x, w)),
        y: r.y + f64::from(denormalize(y, h)),
    })
}

/// Posisi virtual dipercaya selama event terakhir sekecil ini.
const TRUST_WINDOW: Duration = Duration::from_millis(100);
/// Setelah itu, selisih terhadap posisi Quartz sebesar ini memicu sinkronisasi.
const SYNC_TOL: f64 = 1.5;

/// Kursor virtual: posisi yang terakhir kali KITA kirim.
#[derive(Clone, Copy, Debug, PartialEq)]
struct VirtualCursor {
    pos: Point,
    at: Instant,
}

/// Posisi dasar untuk event berikutnya (virtual bila dipercaya, kalau tidak dari Quartz).
fn current_pos(
    cursor: Option<VirtualCursor>,
    now: Instant,
    quartz: impl FnOnce() -> io::Result<Point>,
) -> io::Result<Point> {
    if let Some(c) = cursor {
        if now.saturating_duration_since(c.at) < TRUST_WINDOW {
            return Ok(c.pos);
        }
        let q = quartz()?;
        let close = (q.x - c.pos.x).abs() <= SYNC_TOL && (q.y - c.pos.y).abs() <= SYNC_TOL;
        // Dekat: pertahankan posisi virtual (menjaga pecahan); jauh: ikuti Quartz.
        return Ok(if close { c.pos } else { q });
    }
    quartz()
}

// ------------------------------------------------------------------ hitungan klik

/// Titik: maksimum selisih per sumbu agar klik dihitung beruntun.
const CLICK_SLOP: f64 = 4.0;
/// Bawaan bila `NSEvent.doubleClickInterval` tidak masuk akal.
const DEFAULT_CLICK_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq)]
struct LastClick {
    button: u32,
    pos: Point,
    at: Instant,
    count: i64,
}

/// Mesin status hitungan klik (`kCGMouseEventClickState`): 1, 2, 3, ...
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Clicks {
    last: Option<LastClick>,
}

impl Clicks {
    /// Hitungan untuk `Down` baru; mencatatnya sebagai klik terakhir.
    fn down(&mut self, button: u32, pos: Point, now: Instant, interval: Duration) -> i64 {
        let count = match self.last {
            Some(l)
                if l.button == button
                    && now.saturating_duration_since(l.at) <= interval
                    && (pos.x - l.pos.x).abs() <= CLICK_SLOP
                    && (pos.y - l.pos.y).abs() <= CLICK_SLOP =>
            {
                l.count.saturating_add(1)
            }
            _ => 1,
        };
        self.last = Some(LastClick {
            button,
            pos,
            at: now,
            count,
        });
        count
    }

    /// `Up` memakai hitungan `Down` tombol itu (1 bila tidak ada).
    fn up(&self, button: u32) -> i64 {
        match self.last {
            Some(l) if l.button == button => l.count,
            _ => 1,
        }
    }
}

fn click_interval_from_system() -> Duration {
    let s = objc2_app_kit::NSEvent::doubleClickInterval();
    if s.is_finite() && s > 0.0 && s < 10.0 {
        Duration::from_secs_f64(s)
    } else {
        DEFAULT_CLICK_INTERVAL
    }
}

// ------------------------------------------------------------------ scroll

/// Hasil terjemahan murni `Input` -> tindakan (tanpa menyentuh OS).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// Tidak ada yang dikirim dan tidak dihitung (mis. `Up` tanpa `Down` kita).
    Noop,
    /// Tidak didukung: tidak dikirim, dihitung.
    Unsupported,
    Key {
        code: u16,
        down: bool,
    },
    Button {
        button: u32,
        kind: u32,
        down: bool,
    },
    Motion {
        dx: i32,
        dy: i32,
    },
    MoveTo {
        monitor: u16,
        x: u16,
        y: u16,
    },
    /// Argumen persis untuk `CGEventCreateScrollWheelEvent` (lihat `wheel_args`).
    Scroll {
        units: u32,
        wheel1: i32,
        wheel2: i32,
    },
    /// Gulir yang belum mencapai satu piksel: hanya menambah akumulator.
    ScrollPending,
}

/// `kCGScrollEventUnitPixel`.
const UNIT_PIXEL: u32 = 0;
/// `kCGScrollEventUnitLine`.
const UNIT_LINE: u32 = 1;

/// Piksel Quartz per takik (120/120). TERUKUR, bukan tebakan: 1 takik roda mouse = 1 baris, dan
/// konversi baris -> piksel milik sistem terbaca dari event satuan baris tanpa memposting apa pun:
/// `CGEventCreateScrollWheelEvent(NULL, kCGScrollEventUnitLine, 2, 1, 1)` lalu
/// `CGEventGetIntegerValueField(e, kCGScrollWheelEventPointDeltaAxis1/2)` = 10 piksel per baris
/// (kedua sumbu; macOS 27, Apple Silicon; diukur ulang oleh `measured_px_per_line` /
/// tes `input_tests::scroll_factor_matches_system_line_conversion`). Dipakai sebagai konstanta,
/// bukan dibaca saat runtime: rasio ini tetap milik sistem (tidak tergantung kecepatan gulir
/// pengguna, yang bekerja di lapisan perangkat HID), dan konstanta membuat `wheel_args` murni dan
/// teruji. Bila tes pengukur gagal di OS baru, ubah konstanta ini.
pub const PX_PER_NOTCH: i64 = 10;

/// Ukur konversi baris -> piksel sistem: (sumbu 1 vertikal, sumbu 2 horizontal) untuk 1 baris.
/// Hanya MEMBUAT event (tidak memposting); `None` bila event tak bisa dibuat.
pub fn measured_px_per_line() -> Option<(i64, i64)> {
    // SAFETY: event dibuat, dibaca, dan dilepas di sini; tidak pernah diposting.
    unsafe {
        let e = CGEventCreateScrollWheelEvent(std::ptr::null(), UNIT_LINE, 2, 1i32, 1i32);
        if e.is_null() {
            return None;
        }
        let v = (
            CGEventGetIntegerValueField(e, F_POINT_DELTA_1),
            CGEventGetIntegerValueField(e, F_POINT_DELTA_2),
        );
        CFRelease(e);
        Some(v)
    }
}

/// Sisa gulir per sumbu (`.0` = x horizontal, `.1` = y vertikal) dalam 1/120 piksel (dikali
/// `PX_PER_NOTCH`), selalu |sisa| < 120.
type ScrollAcc = (i64, i64);

fn scroll_axis(acc: &mut i64, delta: i32) -> i32 {
    let total = *acc + i64::from(delta) * PX_PER_NOTCH;
    *acc = total % 120;
    (total / 120).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Satuan K-1: 1/120 takik -> (satuan, wheel1 = vertikal, wheel2 = horizontal) yang
/// diteruskan apa adanya ke Quartz. `None` bila kedua sumbu nol (tidak diposting);
/// sisa tetap tersimpan di `acc`. `acc.0` = sumbu x, `acc.1` = sumbu y.
fn wheel_args(acc: &mut ScrollAcc, dx: i32, dy: i32) -> Option<(u32, i32, i32)> {
    let px = scroll_axis(&mut acc.0, dx);
    let py = scroll_axis(&mut acc.1, dy);
    if px == 0 && py == 0 {
        None
    } else {
        Some((UNIT_PIXEL, py, px))
    }
}

fn translate(input: Input, held: &BTreeSet<Control>, acc: &mut ScrollAcc) -> Action {
    match input {
        // Penerima mencatat `Down` sebelum dispatch. `Down` gagal tidak boleh menimbulkan
        // `Up` sintetis untuk kontrol fisik yang tidak pernah kita miliki.
        Input::Up(c) if !held.contains(&c) => Action::Noop,
        Input::Down(Control::Key(k)) | Input::Up(Control::Key(k)) => match keymap::keycode(k) {
            Some(code) => Action::Key {
                code,
                down: matches!(input, Input::Down(_)),
            },
            None => Action::Unsupported,
        },
        Input::Down(Control::Button(b)) | Input::Up(Control::Button(b)) => {
            let down = matches!(input, Input::Down(_));
            match keymap::mouse_button(b) {
                Some((button, k_down, k_up)) => Action::Button {
                    button,
                    kind: if down { k_down } else { k_up },
                    down,
                },
                None => Action::Unsupported,
            }
        }
        Input::Motion { dx, dy } => Action::Motion { dx, dy },
        Input::Scroll { dx, dy } => match wheel_args(acc, dx, dy) {
            Some((units, wheel1, wheel2)) => Action::Scroll {
                units,
                wheel1,
                wheel2,
            },
            None => Action::ScrollPending,
        },
        Input::MoveTo { monitor, x, y } => Action::MoveTo { monitor, x, y },
    }
}

/// Jenis event dan tombol CG untuk gerak: `*MouseDragged` bila tombol ditahan.
fn move_kind(held: &BTreeSet<Control>) -> (u32, u32) {
    if held.contains(&Control::Button(1)) {
        (6, 0) // leftMouseDragged
    } else if held.contains(&Control::Button(2)) {
        (7, 1) // rightMouseDragged
    } else {
        (3..=5)
            .find(|&button| held.contains(&Control::Button(button)))
            .map_or((5, 0), |button| (27, u32::from(button - 1)))
    }
}

// ------------------------------------------------------------------ posting

/// Event siap posting.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spec {
    Key {
        code: u16,
        down: bool,
        autorepeat: bool,
    },
    Mouse {
        kind: u32,
        button: u32,
        at: Point,
        /// Delta mentah (hanya gerak/seret); `None` untuk tombol.
        delta: Option<(i32, i32)>,
        click: Option<i64>,
    },
    Scroll {
        units: u32,
        wheel1: i32,
        wheel2: i32,
    },
}

/// Flag akhir event: bit lain dari `inherited` (mis. Caps Lock, non-coalesced) dipertahankan,
/// modifier diganti modifier sesi jarak jauh, dan Fn/keypad/Help diganti flag bawaan tuts.
/// Event dari sumber NULL mewarisi Fn basi (mis. setelah panah/F-key), yang membuat `E`
/// diterima sebagai Globe+E dan membuka pemilih emoji.
fn event_flags(inherited: u64, modifiers: u64, intrinsic: u64) -> u64 {
    let owned = modifier_mask() | keymap::FLAG_FN | keymap::FLAG_KEYPAD | keymap::FLAG_HELP;
    (inherited & !owned) | modifiers | intrinsic
}

/// Membuat event, menandai (TAG + modifier), dan memposting.
fn post_spec(spec: &Spec, flags: u64) -> io::Result<()> {
    if !can_post() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Permission to post input events was lost",
        ));
    }
    // SAFETY: event dibuat, diisi, diposting, dan dilepas di sini.
    unsafe {
        let mut intrinsic = 0;
        let event = match *spec {
            Spec::Key {
                code,
                down,
                autorepeat,
            } => {
                intrinsic = keymap::intrinsic_flags(code);
                let e = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
                if !e.is_null() && autorepeat {
                    CGEventSetIntegerValueField(e, F_AUTOREPEAT, 1);
                }
                e
            }
            Spec::Mouse {
                kind,
                button,
                at,
                delta,
                click,
            } => {
                let e = CGEventCreateMouseEvent(std::ptr::null(), kind, at, button);
                if !e.is_null() {
                    if let Some((dx, dy)) = delta {
                        CGEventSetIntegerValueField(e, F_DELTA_X, i64::from(dx));
                        CGEventSetIntegerValueField(e, F_DELTA_Y, i64::from(dy));
                    }
                    if let Some(c) = click {
                        CGEventSetIntegerValueField(e, F_CLICK_STATE, c);
                    }
                }
                e
            }
            Spec::Scroll {
                units,
                wheel1,
                wheel2,
            } => CGEventCreateScrollWheelEvent(std::ptr::null(), units, 2, wheel1, wheel2),
        };
        if event.is_null() {
            return Err(io::Error::other("Could not create the Quartz event"));
        }
        CGEventSetIntegerValueField(event, F_USER_DATA, TAG);
        CGEventSetFlags(event, event_flags(CGEventGetFlags(event), flags, intrinsic));
        CGEventPost(0, event);
        CFRelease(event);
    }
    Ok(())
}

type PostFn = Arc<dyn Fn(&Spec, u64) -> io::Result<()> + Send + Sync>;

/// Titik sentuh OS (diganti di tes agar tidak ada event nyata).
#[derive(Clone)]
struct Os {
    post: PostFn,
    location: fn() -> io::Result<Point>,
    rects: fn() -> Vec<Rect>,
    bounds: fn(&str) -> Option<Rect>,
    local_mods: fn() -> u64,
}

impl Os {
    fn real() -> Os {
        Os {
            post: Arc::new(post_spec),
            location: os_location,
            rects: os_rects,
            bounds: os_bounds,
            local_mods: os_local_mods,
        }
    }
}

pub struct Sink {
    held: BTreeSet<Control>,
    monitors: Vec<MonitorInfo>,
    unsupported: u64,
    unmapped: BTreeSet<u16>,
    scroll_acc: ScrollAcc,
    cursor: Option<VirtualCursor>,
    clicks: Clicks,
    click_interval: Duration,
    repeat_timing: RepeatTiming,
    driver: Option<Driver>,
    os: Os,
}

impl Sink {
    /// KONSTRUKTOR BEKU. Panggil hanya setelah pengguna lokal mengizinkan
    /// sesi ini. `PermissionDenied` bila `CGPreflightPostEventAccess` false.
    pub fn arm() -> io::Result<Sink> {
        if !can_post() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Permission to post input events (Accessibility/Post Event) has not been granted",
            ));
        }
        Ok(Sink::unarmed())
    }

    fn unarmed() -> Sink {
        Sink::with_os(Os::real())
    }

    fn with_os(os: Os) -> Sink {
        Sink {
            held: BTreeSet::new(),
            monitors: Vec::new(),
            unsupported: 0,
            unmapped: BTreeSet::new(),
            scroll_acc: (0, 0),
            cursor: None,
            clicks: Clicks::default(),
            click_interval: click_interval_from_system(),
            repeat_timing: repeat::system_timing().unwrap_or_default(),
            driver: None,
            os,
        }
    }

    /// HID usage tuts yang pernah diterima tetapi belum dipetakan ke macOS (terurut, tanpa
    /// ganda). Aditif; tidak mengubah K-3.
    pub fn unmapped_usages(&self) -> Vec<u16> {
        self.unmapped.iter().copied().collect()
    }

    fn driver(&mut self) -> Option<&Driver> {
        if self.driver.is_none() {
            let post = Arc::clone(&self.os.post);
            self.driver = Driver::spawn(self.repeat_timing, move |usage, flags| {
                let code = keymap::keycode(usage)
                    .ok_or_else(|| io::Error::other("Unmapped key repeat"))?;
                post(
                    &Spec::Key {
                        code,
                        down: true,
                        autorepeat: true,
                    },
                    flags,
                )
            })
            .ok();
        }
        self.driver.as_ref()
    }

    fn apply(&mut self, input: Input) -> io::Result<()> {
        let now = Instant::now();
        let mut acc = self.scroll_acc;
        let action = translate(input, &self.held, &mut acc);
        match action {
            Action::Noop => return Ok(()),
            Action::Unsupported => {
                self.unsupported += 1;
                if let Input::Down(Control::Key(k)) | Input::Up(Control::Key(k)) = input {
                    self.unmapped.insert(k);
                }
                return Ok(());
            }
            // Gulir yang belum mencapai satu piksel hanya menambah akumulator.
            Action::ScrollPending => {
                self.scroll_acc = acc;
                return Ok(());
            }
            _ => {}
        }
        // Hitung flag event yang akan dikirim. Kepemilikan baru dicatat setelah posting berhasil.
        let flags = keymap::modifier_flags_for(|usage| match input {
            Input::Down(Control::Key(key)) if key == usage => true,
            Input::Up(Control::Key(key)) if key == usage => false,
            _ => self.held.contains(&Control::Key(usage)),
        });
        let mut cursor = self.cursor;
        let mut clicks = self.clicks;
        let spec = match action {
            Action::Key { code, down } => Spec::Key {
                code,
                down,
                autorepeat: false,
            },
            Action::Button { button, kind, down } => {
                let at = current_pos(cursor, now, self.os.location)?;
                let click = if down {
                    clicks.down(button, at, now, self.click_interval)
                } else {
                    clicks.up(button)
                };
                Spec::Mouse {
                    kind,
                    button,
                    at,
                    delta: None,
                    click: Some(click),
                }
            }
            Action::Motion { dx, dy } => {
                let base = current_pos(cursor, now, self.os.location)?;
                let at = clamp_to_union(
                    Point {
                        x: base.x + f64::from(dx),
                        y: base.y + f64::from(dy),
                    },
                    &(self.os.rects)(),
                );
                cursor = Some(VirtualCursor { pos: at, at: now });
                let (kind, button) = move_kind(&self.held);
                Spec::Mouse {
                    kind,
                    button,
                    at,
                    delta: Some((dx, dy)),
                    click: None,
                }
            }
            Action::MoveTo { monitor, x, y } => {
                match move_target(&self.monitors, monitor, x, y, self.os.bounds) {
                    // monitor tidak dikenal -> Ok + dihitung.
                    None => {
                        self.unsupported += 1;
                        return Ok(());
                    }
                    Some(at) => {
                        cursor = Some(VirtualCursor { pos: at, at: now });
                        let (kind, button) = move_kind(&self.held);
                        Spec::Mouse {
                            kind,
                            button,
                            at,
                            delta: Some((0, 0)),
                            click: None,
                        }
                    }
                }
            }
            Action::Scroll {
                units,
                wheel1,
                wheel2,
            } => Spec::Scroll {
                units,
                wheel1,
                wheel2,
            },
            Action::Noop | Action::Unsupported | Action::ScrollPending => return Ok(()),
        };
        // Tuts non-modifier dilepas: hentikan ulangan SEBELUM `Up` diposting (utas pengulang
        // memposting sambil memegang kunci, jadi tidak ada keyDown sesudah `Up`).
        if let Input::Up(Control::Key(k)) = input {
            if let Some(d) = &self.driver {
                d.release(k);
            }
        }
        // Mouse/gulir: gabungkan modifier fisik lokal (lihat dokumentasi modul).
        let flags = match spec {
            Spec::Key { .. } => flags,
            Spec::Mouse { .. } | Spec::Scroll { .. } => flags | (self.os.local_mods)(),
        };
        (self.os.post)(&spec, flags)?;
        match input {
            Input::Down(control) => {
                self.held.insert(control);
            }
            Input::Up(control) => {
                self.held.remove(&control);
            }
            _ => {}
        }
        self.scroll_acc = acc;
        self.cursor = cursor;
        self.clicks = clicks;
        if let Input::Down(Control::Key(k)) | Input::Up(Control::Key(k)) = input {
            if let Some(d) = &self.driver {
                d.set_flags(flags);
            }
            if matches!(input, Input::Down(_)) && !keymap::is_modifier(k) {
                if let Some(d) = self.driver() {
                    d.press(k, flags);
                }
            }
        }
        Ok(())
    }
}

impl InputSink for Sink {
    fn caps(&self) -> SinkCaps {
        SinkCaps {
            pointer_absolute: true,
            keyboard: true,
            buttons: true,
            scroll: true,
        }
    }

    fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
        self.monitors = monitors.to_vec();
    }

    fn dispatch(&mut self, input: Input) -> io::Result<()> {
        // Galat posting ulangan (mis. izin hilang) dilaporkan sekali; ulangan sudah berhenti.
        if let Some(e) = self.driver.as_ref().and_then(Driver::take_failure) {
            return Err(e);
        }
        self.apply(input)
    }

    fn unsupported_count(&self) -> u64 {
        self.unsupported
    }

    fn cleanup_pending(&self) -> bool {
        !self.held.is_empty()
    }

    fn pointer(&self) -> Option<(i32, i32)> {
        self.cursor
            .map(|c| (c.pos.x.floor() as i32, c.pos.y.floor() as i32))
    }

    /// Menghentikan ulangan dan melepas semua tuts/tombol yang masih tertahan. Yang gagal tetap
    /// tercatat agar bisa dicoba lagi; galat pertama dikembalikan setelah semuanya dicoba.
    fn finish_cleanup(&mut self) -> io::Result<()> {
        if let Some(d) = &self.driver {
            d.cancel_all();
            let _ = d.take_failure(); // pelepasan di bawah melaporkan galat OS yang sama
        }
        // Sisa gulir < 1 px dibuang agar tidak bocor ke lease berikutnya.
        self.scroll_acc = (0, 0);
        let pending: Vec<Control> = self.held.iter().copied().collect();
        let mut first_err = None;
        for c in pending {
            if let Err(e) = self.apply(Input::Up(c)) {
                first_err.get_or_insert(e);
            }
        }
        // Hitungan klik dan cache kursor direset SESUDAH `Up` (yang memakai hitungan `Down`-nya).
        self.clicks = Clicks::default();
        self.cursor = None;
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        let _ = self.finish_cleanup();
    }
}

#[cfg(test)]
mod input_tests {
    use super::*;
    use std::io::ErrorKind;
    use std::sync::Mutex;

    // ---- sink dengan OS palsu: TIDAK ADA event nyata yang diposting ----
    type Log = Arc<Mutex<Vec<(Spec, u64)>>>;

    fn fake_rects() -> Vec<Rect> {
        vec![
            Rect {
                x: 0.0,
                y: 0.0,
                w: 1000.0,
                h: 800.0,
            },
            Rect {
                x: 1000.0,
                y: 0.0,
                w: 500.0,
                h: 600.0,
            },
        ]
    }
    fn fake_bounds(id: &str) -> Option<Rect> {
        match id {
            "A" => Some(fake_rects()[0]),
            "B" => Some(fake_rects()[1]),
            _ => None,
        }
    }
    fn fake_location() -> io::Result<Point> {
        Ok(Point { x: 500.0, y: 400.0 })
    }
    fn mon(id: &str) -> MonitorInfo {
        MonitorInfo {
            id: id.into(),
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            scale_milli: 1000,
            primary: false,
        }
    }
    fn fake_sink() -> (Sink, Log) {
        let log: Log = Arc::default();
        let l = Arc::clone(&log);
        let mut s = Sink::with_os(Os {
            post: Arc::new(move |spec, flags| {
                l.lock().unwrap().push((*spec, flags));
                Ok(())
            }),
            location: fake_location,
            rects: fake_rects,
            bounds: fake_bounds,
            local_mods: || 0,
        });
        s.click_interval = Duration::from_secs(60);
        s.repeat_timing = RepeatTiming {
            delay: Duration::from_millis(30),
            interval: Duration::from_millis(10),
        };
        s.set_monitors(&[mon("A"), mon("B")]);
        (s, log)
    }
    fn specs(log: &Log) -> Vec<Spec> {
        log.lock().unwrap().iter().map(|e| e.0).collect()
    }
    fn at_of(s: &Spec) -> Point {
        match s {
            Spec::Mouse { at, .. } => *at,
            other => panic!("bukan event mouse: {other:?}"),
        }
    }

    #[test]
    fn stale_fn_flag_never_reaches_letters() {
        use keymap::{intrinsic_flags, FLAG_FN, FLAG_HELP, FLAG_KEYPAD, FLAG_SHIFT};
        let caps_lock = 1 << 16;
        let stale = FLAG_FN | FLAG_KEYPAD | FLAG_HELP | caps_lock | 0x100;
        // `E` (kVK 14) dengan Fn basi -> Fn dibuang (tanpa itu: Globe+E = pemilih emoji).
        let e = event_flags(stale, FLAG_SHIFT | 0x2, intrinsic_flags(14));
        assert_eq!(e, caps_lock | 0x100 | FLAG_SHIFT | 0x2);
        // Tuts yang memang membawa Fn/keypad pada keyboard fisik tetap membawanya.
        let left_arrow = event_flags(0, 0, intrinsic_flags(123));
        assert_eq!(left_arrow, FLAG_FN | FLAG_KEYPAD);
        // F1, Forward Delete, keypad 1.
        assert_eq!(event_flags(0, 0, intrinsic_flags(122)), FLAG_FN);
        assert_eq!(event_flags(0, 0, intrinsic_flags(117)), FLAG_FN);
        assert_eq!(event_flags(0, 0, intrinsic_flags(83)), FLAG_KEYPAD);
        // Help/Insert dan Keypad Clear mengikuti flag bawaan macOS.
        assert_eq!(event_flags(0, 0, intrinsic_flags(114)), FLAG_FN | FLAG_HELP);
        assert_eq!(event_flags(0, 0, intrinsic_flags(71)), FLAG_FN);
        // Tidak ada tuts huruf/angka/tanda baca yang membawa Fn.
        for code in (0x04..=0x38u16).filter_map(keymap::keycode) {
            assert_eq!(intrinsic_flags(code), 0, "kVK {code}");
        }
    }

    #[test]
    fn shared_pointer_is_the_virtual_cursor_and_mouse_events_carry_local_modifiers() {
        let (mut s, log) = fake_sink();
        s.os.local_mods = || keymap::FLAG_SHIFT | 0x2; // Shift kiri fisik di Mac ini
        assert_eq!(s.pointer(), None, "belum ada gerak: tidak diketahui");
        s.dispatch(Input::Down(Control::Key(0xe3))).unwrap(); // Cmd kiri jarak jauh
        s.dispatch(Input::Motion { dx: 2000, dy: -7 }).unwrap(); // dijepit ke tepi gabungan
        assert_eq!(s.pointer(), Some((1499, 393)));
        s.dispatch(Input::MoveTo {
            monitor: 0,
            x: 0,
            y: 65535,
        })
        .unwrap();
        assert_eq!(s.pointer(), Some((0, 799)));
        s.dispatch(Input::Down(Control::Button(1))).unwrap();
        s.dispatch(Input::Scroll { dx: 0, dy: 120 }).unwrap();
        let remote = keymap::FLAG_META | 0x8;
        let flags: Vec<u64> = log.lock().unwrap().iter().map(|e| e.1).collect();
        let both = remote | keymap::FLAG_SHIFT | 0x2;
        assert_eq!(
            flags,
            [remote, both, both, both, both],
            "tuts hanya modifier jarak jauh; gerak/klik/gulir ditambah modifier lokal"
        );
    }

    fn tr(input: Input, held: &[Control]) -> Action {
        let held: BTreeSet<Control> = held.iter().copied().collect();
        translate(input, &held, &mut (0, 0))
    }

    #[test]
    fn k1_native_shortcuts_reach_sink_with_side_flags() {
        use crate::capture::{simulate, FakeEvent};
        use tetituts::ports::{CaptureMode, Captured, Chord};
        for (modifier, letter, flags, side) in [
            (59, 8, keymap::FLAG_CTRL, 0x1),
            (55, 9, keymap::FLAG_META, 0x8),
            (54, 9, keymap::FLAG_META, 0x10),
        ] {
            let event = |kind, code, flags| FakeEvent {
                kind,
                fields: vec![(9, code)],
                flags,
                x: 0.,
                y: 0.,
            };
            let events = [
                event(12, modifier, flags),
                event(10, letter, flags),
                event(11, letter, flags),
                event(12, modifier, 0),
            ];
            let (mut sink, log) = fake_sink();
            sink.repeat_timing.delay = Duration::from_secs(60);
            for captured in simulate(CaptureMode::Suppress, &Chord::default(), &events) {
                let Captured::Input { input, .. } = captured else {
                    panic!("input diharapkan")
                };
                sink.dispatch(input).unwrap();
            }
            let expected = [
                (modifier, true, flags | side),
                (letter, true, flags | side),
                (letter, false, flags | side),
                (modifier, false, 0),
            ]
            .map(|(code, down, flags)| {
                (
                    Spec::Key {
                        code: code as u16,
                        down,
                        autorepeat: false,
                    },
                    flags,
                )
            });
            assert_eq!(&*log.lock().unwrap(), &expected);
            assert!(!sink.cleanup_pending());
        }
    }

    #[test]
    fn translation_follows_k1() {
        assert_eq!(
            tr(Input::Down(Control::Key(0x04)), &[]),
            Action::Key {
                code: 0,
                down: true
            }
        );
        assert_eq!(
            tr(Input::Up(Control::Key(0xe7)), &[Control::Key(0xe7)]),
            Action::Key {
                code: 54,
                down: false
            }
        );
        assert_eq!(
            tr(Input::Down(Control::Button(2)), &[]),
            Action::Button {
                button: 1,
                kind: 3,
                down: true
            }
        );
        assert_eq!(
            tr(Input::Motion { dx: 3, dy: -4 }, &[]),
            Action::Motion { dx: 3, dy: -4 }
        );
        assert_eq!(
            tr(
                Input::MoveTo {
                    monitor: 1,
                    x: 2,
                    y: 3
                },
                &[]
            ),
            Action::MoveTo {
                monitor: 1,
                x: 2,
                y: 3
            }
        );
    }

    #[test]
    fn unmapped_controls_are_unsupported_not_errors() {
        assert_eq!(
            tr(Input::Down(Control::Key(0xffff)), &[]),
            Action::Unsupported
        );
        assert_eq!(
            tr(Input::Down(Control::Button(6)), &[]),
            Action::Unsupported
        );
        // Up tanpa Down milik kita: tidak ada efek, tidak dihitung.
        assert_eq!(tr(Input::Up(Control::Key(0x04)), &[]), Action::Noop);
    }

    // ---- MoveTo ----
    #[test]
    fn input_move_target_denormalizes_inside_screen() {
        let ms = [mon("A"), mon("B")];
        let t = |m, x, y| move_target(&ms, m, x, y, fake_bounds).unwrap();
        assert_eq!(t(0, 0, 0), Point { x: 0.0, y: 0.0 });
        // 65535 = piksel terakhir di dalam layar (bukan lebar/tinggi).
        assert_eq!(t(0, 65535, 65535), Point { x: 999.0, y: 799.0 });
        // Layar kedua memakai asal globalnya sendiri.
        assert_eq!(t(1, 0, 0), Point { x: 1000.0, y: 0.0 });
        assert_eq!(
            t(1, 65535, 65535),
            Point {
                x: 1499.0,
                y: 599.0
            }
        );
        // Tengah (pembulatan ke terdekat, K-1/layout::denormalize).
        assert_eq!(t(0, 32768, 32768), Point { x: 500.0, y: 400.0 });
    }

    #[test]
    fn input_move_target_unknown_is_none() {
        let ms = [mon("A"), mon("ZZZ")];
        assert!(move_target(&ms, 5, 0, 0, fake_bounds).is_none()); // indeks di luar daftar
        assert!(move_target(&ms, 1, 0, 0, fake_bounds).is_none()); // UUID tak dikenal
        assert!(move_target(&[], 0, 0, 0, fake_bounds).is_none()); // daftar kosong
        let zero = |_: &str| {
            Some(Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            })
        };
        assert!(move_target(&ms, 0, 0, 0, zero).is_none());
    }

    #[test]
    fn input_moveto_dispatch_posts_absolute_and_counts_unknown() {
        let (mut s, log) = fake_sink();
        s.dispatch(Input::MoveTo {
            monitor: 1,
            x: 65535,
            y: 0,
        })
        .unwrap();
        let sp = specs(&log);
        assert_eq!(sp.len(), 1);
        assert_eq!(at_of(&sp[0]), Point { x: 1499.0, y: 0.0 });
        assert!(matches!(sp[0], Spec::Mouse { kind: 5, .. }));
        // monitor tak dikenal -> Ok + hitung, tidak ada event.
        s.dispatch(Input::MoveTo {
            monitor: 9,
            x: 0,
            y: 0,
        })
        .unwrap();
        assert_eq!(specs(&log).len(), 1);
        assert_eq!(s.unsupported_count(), 1);
        // Tanpa daftar sama sekali.
        s.set_monitors(&[]);
        s.dispatch(Input::MoveTo {
            monitor: 0,
            x: 0,
            y: 0,
        })
        .unwrap();
        assert_eq!(s.unsupported_count(), 2);
        assert!(!s.cleanup_pending());
    }

    #[test]
    fn input_moveto_with_button_held_is_drag() {
        let (mut s, log) = fake_sink();
        s.dispatch(Input::Down(Control::Button(1))).unwrap();
        s.dispatch(Input::MoveTo {
            monitor: 0,
            x: 100,
            y: 100,
        })
        .unwrap();
        assert!(matches!(
            specs(&log)[1],
            Spec::Mouse {
                kind: 6,
                button: 0,
                ..
            }
        ));
    }

    // ---- Motion ----
    #[test]
    fn input_clamp_to_union_stays_in_screens() {
        let r = fake_rects();
        let c = |x, y| clamp_to_union(Point { x, y }, &r);
        assert_eq!(c(10.0, 10.0), Point { x: 10.0, y: 10.0 });
        assert_eq!(c(-50.0, -50.0), Point { x: 0.0, y: 0.0 });
        assert_eq!(
            c(5000.0, 5000.0),
            Point {
                x: 1499.0,
                y: 599.0
            }
        );
    }

    #[test]
    fn input_clamp_to_union_picks_nearest_rect() {
        let r = fake_rects();
        // x=1200,y=700 berada di luar kedua persegi (layar 2 hanya sampai y=599, layar 1 sampai x=999):
        let p = clamp_to_union(
            Point {
                x: 1200.0,
                y: 700.0,
            },
            &r,
        );
        assert_eq!(
            p,
            Point {
                x: 1200.0,
                y: 599.0
            }
        );
        // Tanpa persegi: apa adanya.
        let q = Point { x: -9.0, y: 7.0 };
        assert_eq!(clamp_to_union(q, &[]), q);
    }

    #[test]
    fn input_motion_uses_virtual_cursor_and_fills_deltas() {
        let (mut s, log) = fake_sink();
        for _ in 0..3 {
            s.dispatch(Input::Motion { dx: 10, dy: -4 }).unwrap();
        }
        let sp = specs(&log);
        // Delta berurutan menumpuk dari posisi virtual (bukan dibaca ulang dari Quartz): 500,400 awal.
        assert_eq!(at_of(&sp[0]), Point { x: 510.0, y: 396.0 });
        assert_eq!(at_of(&sp[1]), Point { x: 520.0, y: 392.0 });
        assert_eq!(at_of(&sp[2]), Point { x: 530.0, y: 388.0 });
        assert!(matches!(
            sp[2],
            Spec::Mouse {
                kind: 5,
                delta: Some((10, -4)),
                click: None,
                ..
            }
        ));
    }

    #[test]
    fn input_motion_is_clamped_and_delta_stays_raw() {
        let (mut s, log) = fake_sink();
        s.dispatch(Input::Motion {
            dx: -100_000,
            dy: -100_000,
        })
        .unwrap();
        let sp = specs(&log);
        assert_eq!(at_of(&sp[0]), Point { x: 0.0, y: 0.0 });
        assert!(matches!(
            sp[0],
            Spec::Mouse {
                delta: Some((-100_000, -100_000)),
                ..
            }
        ));
    }

    #[test]
    fn input_motion_drag_kind_follows_held_button() {
        assert_eq!(move_kind(&BTreeSet::new()), (5, 0));
        let h = |b| BTreeSet::from([Control::Button(b)]);
        assert_eq!(move_kind(&h(1)), (6, 0));
        assert_eq!(move_kind(&h(2)), (7, 1));
        assert_eq!(move_kind(&h(3)), (27, 2));
        let (mut s, log) = fake_sink();
        s.dispatch(Input::Down(Control::Button(2))).unwrap();
        s.dispatch(Input::Motion { dx: 1, dy: 1 }).unwrap();
        s.dispatch(Input::Up(Control::Button(2))).unwrap();
        s.dispatch(Input::Motion { dx: 1, dy: 1 }).unwrap();
        let sp = specs(&log);
        assert!(matches!(
            sp[1],
            Spec::Mouse {
                kind: 7,
                button: 1,
                ..
            }
        ));
        assert!(matches!(sp[3], Spec::Mouse { kind: 5, .. }));
    }

    #[test]
    fn input_current_pos_trusts_recent_virtual_and_resyncs_when_stale() {
        let t0 = Instant::now();
        let v = VirtualCursor {
            pos: Point { x: 10.0, y: 10.0 },
            at: t0,
        };
        let far = || Ok(Point { x: 300.0, y: 300.0 });
        let near = || Ok(Point { x: 10.5, y: 9.5 });
        // Baru: virtual dipercaya walau Quartz tertinggal/berbeda.
        let recent = t0 + Duration::from_millis(20);
        assert_eq!(current_pos(Some(v), recent, far).unwrap(), v.pos);
        // Lama + menyimpang: ikuti Quartz.
        let stale = t0 + Duration::from_secs(1);
        assert_eq!(
            current_pos(Some(v), stale, far).unwrap(),
            Point { x: 300.0, y: 300.0 }
        );
        // Lama + dekat: pertahankan virtual.
        assert_eq!(current_pos(Some(v), stale, near).unwrap(), v.pos);
        // Belum ada virtual: Quartz.
        assert_eq!(
            current_pos(None, t0, far).unwrap(),
            Point { x: 300.0, y: 300.0 }
        );
        // Galat membaca Quartz diteruskan.
        assert!(current_pos(None, t0, || Err(io::Error::other("x"))).is_err());
    }

    // ---- hitungan klik ----
    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[test]
    fn input_clicks_double_triple_and_reset() {
        let t0 = Instant::now();
        let iv = Duration::from_millis(500);
        let ms = |n| t0 + Duration::from_millis(n);
        let mut c = Clicks::default();
        assert_eq!(c.down(0, p(10.0, 10.0), ms(0), iv), 1);
        assert_eq!(c.up(0), 1);
        assert_eq!(c.down(0, p(12.0, 11.0), ms(200), iv), 2);
        assert_eq!(c.up(0), 2);
        assert_eq!(c.down(0, p(12.0, 11.0), ms(400), iv), 3);
        assert_eq!(c.up(0), 3);
        // Selang terlalu lama: kembali 1.
        assert_eq!(c.down(0, p(12.0, 11.0), ms(1000), iv), 1);
        // Tepat di batas selang masih beruntun.
        assert_eq!(c.down(0, p(12.0, 11.0), ms(1500), iv), 2);
    }

    #[test]
    fn input_clicks_distance_and_button_break_the_chain() {
        let t0 = Instant::now();
        let iv = Duration::from_millis(500);
        let mut c = Clicks::default();
        assert_eq!(c.down(0, p(0.0, 0.0), t0, iv), 1);
        // Terlalu jauh.
        assert_eq!(c.down(0, p(5.0, 0.0), t0, iv), 1);
        // Tombol lain memulai ulang, dan Up tombol yang tak dikenal = 1.
        assert_eq!(c.down(1, p(5.0, 0.0), t0, iv), 1);
        assert_eq!(c.up(0), 1);
        // Tombol kiri sesudah kanan tidak menyambung rantai lama.
        assert_eq!(c.down(0, p(5.0, 0.0), t0, iv), 1);
        // Tepat di ambang jarak masih beruntun.
        assert_eq!(c.down(0, p(9.0, 4.0), t0, iv), 2);
    }

    #[test]
    fn input_dispatch_sets_click_state_on_down_and_up() {
        let (mut s, log) = fake_sink();
        for _ in 0..2 {
            s.dispatch(Input::Down(Control::Button(1))).unwrap();
            s.dispatch(Input::Up(Control::Button(1))).unwrap();
        }
        let clicks: Vec<Option<i64>> = specs(&log)
            .iter()
            .map(|e| match e {
                Spec::Mouse { click, .. } => *click,
                _ => panic!(),
            })
            .collect();
        assert_eq!(clicks, [Some(1), Some(1), Some(2), Some(2)]);
        // Nol selang: bukan klik ganda lagi.
        s.click_interval = Duration::ZERO;
        s.dispatch(Input::Down(Control::Button(1))).unwrap();
        s.dispatch(Input::Up(Control::Button(1))).unwrap();
        assert!(matches!(specs(&log)[5], Spec::Mouse { click: Some(1), .. }));
    }

    #[test]
    fn input_click_interval_from_system_is_sane() {
        let d = click_interval_from_system();
        assert!(d > Duration::ZERO && d < Duration::from_secs(10), "{d:?}");
        eprintln!("input doubleClickInterval: {d:?}");
    }

    // ---- scroll ----
    #[test]
    fn input_scroll_factor_matches_system_line_conversion() {
        let (v, h) = measured_px_per_line().expect("event scroll satuan baris");
        eprintln!("input scroll terukur: 1 baris = {v} px (vertikal), {h} px (horizontal)");
        assert_eq!(v, PX_PER_NOTCH, "perbarui PX_PER_NOTCH + komentarnya");
        assert_eq!(h, PX_PER_NOTCH);
    }

    #[test]
    fn input_scroll_pixel_units_pass_through_unchanged() {
        // Event satuan piksel membawa nilai piksel apa adanya (tidak dikonversi lagi oleh sistem)
        // dan tanda dipertahankan di kedua sumbu. Hanya membuat event, tidak memposting.
        // SAFETY: event dibuat/dibaca/dilepas lokal.
        unsafe {
            let e = CGEventCreateScrollWheelEvent(std::ptr::null(), UNIT_PIXEL, 2, 7i32, -3i32);
            assert!(!e.is_null());
            assert_eq!(CGEventGetIntegerValueField(e, F_POINT_DELTA_1), 7);
            assert_eq!(CGEventGetIntegerValueField(e, F_POINT_DELTA_2), -3);
            CFRelease(e);
        }
    }

    #[test]
    fn input_wheel_unit_is_pixel() {
        let mut acc = (0, 0);
        let (units, _, _) = wheel_args(&mut acc, 0, 120).unwrap();
        assert_eq!(units, 0); // kCGScrollEventUnitPixel
    }

    #[test]
    fn input_wheel_direction_matches_k1() {
        // positif vertikal = atas, positif horizontal = kiri. Konvensi Quartz sama
        // (wheel1 positif = atas, wheel2 positif = kiri): tanda diteruskan tanpa dibalik.
        let mut acc = (0, 0);
        let px = PX_PER_NOTCH as i32;
        assert_eq!(wheel_args(&mut acc, 0, 120), Some((0, px, 0))); // atas
        assert_eq!(wheel_args(&mut acc, 0, -120), Some((0, -px, 0))); // bawah
        assert_eq!(wheel_args(&mut acc, 120, 0), Some((0, 0, px))); // kiri
        assert_eq!(wheel_args(&mut acc, -120, 0), Some((0, 0, -px))); // kanan
                                                                      // y = wheel1 (vertikal), x = wheel2 (horizontal).
        assert_eq!(wheel_args(&mut acc, 240, 120), Some((0, px, 2 * px)));
        assert_eq!(acc, (0, 0));
    }

    #[test]
    fn input_wheel_one_notch_is_px_per_notch_pixels() {
        let mut acc = (0, 0);
        let px = PX_PER_NOTCH as i32;
        assert_eq!(wheel_args(&mut acc, 0, 120), Some((0, px, 0)));
        assert_eq!(acc, (0, 0));
        assert_eq!(wheel_args(&mut acc, 120, 0), Some((0, 0, px)));
        assert_eq!(acc, (0, 0));
    }

    #[test]
    fn input_wheel_fine_steps_accumulate_and_carry_remainder() {
        // Setelah 120 langkah 1/120 takik tepat satu takik = PX_PER_NOTCH piksel keluar.
        let mut acc = (0, 0);
        let mut emitted = 0;
        for _ in 0..120 {
            if let Some((_, w1, _)) = wheel_args(&mut acc, 0, 1) {
                emitted += w1;
            }
        }
        assert_eq!(emitted, PX_PER_NOTCH as i32);
        assert_eq!(acc, (0, 0));
        // Sisa dibawa dengan tanda: -1/120 takik tidak hilang.
        let mut acc = (0, 0);
        assert_eq!(wheel_args(&mut acc, 0, -1), None);
        assert_eq!(acc.1, -PX_PER_NOTCH);
        // Total keluar + sisa selalu = masukan * faktor.
        let mut acc = (0, 0);
        let mut sum = 0i64;
        let mut fed = 0i64;
        for d in [50, 50, 50, -7, 33, 120, -300] {
            fed += i64::from(d);
            if let Some((_, w1, _)) = wheel_args(&mut acc, 0, d) {
                sum += i64::from(w1);
            }
        }
        assert_eq!(sum * 120 + acc.1, fed * PX_PER_NOTCH);
    }

    #[test]
    fn input_wheel_zero_is_none_and_huge_does_not_overflow() {
        let mut acc = (0, 0);
        assert_eq!(wheel_args(&mut acc, 0, 0), None);
        assert_eq!(acc, (0, 0));
        assert!(wheel_args(&mut acc, i32::MAX, i32::MIN).is_some());
    }

    #[test]
    fn input_finish_cleanup_discards_scroll_remainder() {
        let (mut s, _log) = fake_sink();
        s.dispatch(Input::Scroll { dx: 1, dy: 1 }).unwrap();
        assert_ne!(s.scroll_acc, (0, 0));
        assert!(s.finish_cleanup().is_ok());
        assert_eq!(s.scroll_acc, (0, 0));
    }

    // ---- tuts, pengulangan, pembersihan ----
    #[test]
    fn input_unmapped_usages_are_reported_without_posting() {
        let (mut s, log) = fake_sink();
        s.dispatch(Input::Down(Control::Key(0xffff))).unwrap();
        s.dispatch(Input::Up(Control::Key(0xffff))).unwrap(); // Up tanpa Down: Noop
        s.dispatch(Input::Down(Control::Key(0x32))).unwrap(); // non-US #
        s.dispatch(Input::Down(Control::Key(0x32))).unwrap();
        s.dispatch(Input::Down(Control::Button(6))).unwrap();
        assert_eq!(s.unmapped_usages(), vec![0x32, 0xffff]);
        assert_eq!(s.unsupported_count(), 4);
        assert!(!s.cleanup_pending());
        assert!(specs(&log).is_empty());
    }

    #[test]
    fn input_key_repeat_runs_while_held_and_stops_on_up() {
        let (mut s, log) = fake_sink();
        s.dispatch(Input::Down(Control::Key(0xe1))).unwrap(); // shift
        s.dispatch(Input::Down(Control::Key(0x04))).unwrap(); // a

        // Wait for both key-downs and three repeats before releasing the key.
        let deadline = Instant::now() + Duration::from_secs(3);
        while log.lock().unwrap().len() < 5 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        s.dispatch(Input::Up(Control::Key(0x04))).unwrap();
        let after_up = specs(&log).len();
        let repeats: Vec<_> = log
            .lock()
            .unwrap()
            .iter()
            .filter(|(sp, _)| {
                matches!(
                    sp,
                    Spec::Key {
                        autorepeat: true,
                        ..
                    }
                )
            })
            .cloned()
            .collect();
        assert!(repeats.len() >= 3, "{repeats:?}");
        // keyDown berulang membawa kode 'a' dan modifier Shift yang sedang ditahan.
        assert!(repeats.iter().all(|(sp, f)| *sp
            == Spec::Key {
                code: 0,
                down: true,
                autorepeat: true
            }
            && *f == (keymap::FLAG_SHIFT | 0x2)));
        // Setelah Up, tidak ada event lagi (Up adalah event terakhir untuk tuts itu).
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(specs(&log).len(), after_up);
        assert!(matches!(
            specs(&log).last().unwrap(),
            Spec::Key {
                code: 0,
                down: false,
                autorepeat: false
            }
        ));
    }

    #[test]
    fn input_modifier_alone_never_repeats_and_cleanup_stops_repeat() {
        let (mut s, log) = fake_sink();
        s.dispatch(Input::Down(Control::Key(0xe0))).unwrap();
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(specs(&log).len(), 1);
        s.dispatch(Input::Down(Control::Key(0x05))).unwrap(); // b
        std::thread::sleep(Duration::from_millis(100));
        assert!(s.cleanup_pending());
        s.finish_cleanup().unwrap();
        assert!(!s.cleanup_pending());
        let n = specs(&log).len();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(specs(&log).len(), n, "ulangan berlanjut setelah cleanup");
        // Dua Up (b dan Ctrl) diposting oleh cleanup.
        let ups = specs(&log)
            .iter()
            .filter(|e| matches!(e, Spec::Key { down: false, .. }))
            .count();
        assert_eq!(ups, 2);
    }

    #[test]
    fn input_repeat_post_failure_stops_and_is_reported_once() {
        let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (f, n) = (Arc::clone(&fail), Arc::new(Mutex::new(0u32)));
        let n2 = Arc::clone(&n);
        let mut s = Sink::with_os(Os {
            post: Arc::new(move |spec, _| {
                if matches!(
                    spec,
                    Spec::Key {
                        autorepeat: true,
                        ..
                    }
                ) {
                    *n2.lock().unwrap() += 1;
                    if f.load(std::sync::atomic::Ordering::SeqCst) {
                        return Err(io::Error::new(ErrorKind::PermissionDenied, "x"));
                    }
                }
                Ok(())
            }),
            location: fake_location,
            rects: fake_rects,
            bounds: fake_bounds,
            local_mods: || 0,
        });
        s.repeat_timing = RepeatTiming {
            delay: Duration::from_millis(20),
            interval: Duration::from_millis(10),
        };
        fail.store(true, std::sync::atomic::Ordering::SeqCst);
        s.dispatch(Input::Down(Control::Key(0x04))).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            *n.lock().unwrap(),
            1,
            "ulangan harus berhenti setelah galat"
        );
        assert_eq!(
            s.dispatch(Input::Motion { dx: 1, dy: 1 })
                .unwrap_err()
                .kind(),
            ErrorKind::PermissionDenied
        );
        assert!(s.dispatch(Input::Motion { dx: 1, dy: 1 }).is_ok());
    }

    #[test]
    fn input_drop_joins_repeat_thread() {
        let (mut s, log) = fake_sink();
        s.dispatch(Input::Down(Control::Key(0x04))).unwrap();
        std::thread::sleep(Duration::from_millis(80));
        drop(s);
        let n = specs(&log).len();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(specs(&log).len(), n, "utas masih memposting setelah Drop");
    }

    #[test]
    fn input_failed_down_is_not_held_and_does_not_repeat() {
        let mut s = Sink::with_os(Os {
            post: Arc::new(|_, _| Err(io::Error::new(ErrorKind::PermissionDenied, "x"))),
            location: fake_location,
            rects: fake_rects,
            bounds: fake_bounds,
            local_mods: || 0,
        });
        let err = s.dispatch(Input::Down(Control::Key(0x04))).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::PermissionDenied);
        assert!(!s.cleanup_pending());
        assert!(s.driver.is_none());
        assert!(s.dispatch(Input::Up(Control::Key(0x04))).is_ok());
    }

    #[test]
    fn input_caps_are_honest() {
        let caps = Sink::unarmed().caps();
        assert!(caps.pointer_absolute && caps.keyboard && caps.buttons && caps.scroll);
    }

    #[test]
    fn input_arm_is_fail_closed_without_permission() {
        if !can_post() {
            let err = Sink::arm().err().expect("harus gagal");
            assert_eq!(err.kind(), ErrorKind::PermissionDenied);
        } else {
            // Izin ada: arm berhasil (tanpa memposting event).
            assert!(Sink::arm().is_ok());
        }
    }

    #[test]
    fn input_real_post_without_permission_is_permission_denied() {
        // Cabang tanpa izin dari `post_spec`; bila izin ada, tidak memposting apa pun.
        if !can_post() {
            let spec = Spec::Key {
                code: 0,
                down: true,
                autorepeat: false,
            };
            assert_eq!(
                post_spec(&spec, 0).unwrap_err().kind(),
                ErrorKind::PermissionDenied
            );
        } else {
            eprintln!("dilewati: izin posting ada");
        }
    }
}
