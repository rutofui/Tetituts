//! Injeksi input macOS (sisi tujuan): `Input` K-1 -> event Quartz (`CGEventPost`).
//! Disalin dari `desktop/src/macos_input.rs` lalu dibungkus sebagai `InputSink` (K-3).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `inject::Sink::arm() -> io::Result<Sink>`
//! (impl `tetituts::ports::InputSink`; `PermissionDenied` bila posting event tidak
//! diizinkan OS). Pengisi: WS-20 (tanda tangan tidak boleh berubah).
//!
//! Aturan:
//! - `arm` adalah batas otorisasi lokal eksplisit; tidak pernah memunculkan dialog izin
//!   (hanya `CGPreflightPostEventAccess`). Pemanggil memvalidasi lease sebelum tiap
//!   `dispatch`, membatalkannya sebelum pembersihan, dan mencoba ulang pelepasan yang gagal
//!   (`cleanup_pending`/`finish_cleanup`).
//! - Semua event diberi `keymap::TAG` agar `capture` mengabaikan event buatan sendiri.
//! - `Scroll` K-1 dalam 1/120 takik (positif horizontal = kiri, vertikal = atas); diubah
//!   ke PIKSEL Quartz (`kCGScrollEventUnitPixel` = 0, sesuai kontrak kecocokan-port.md)
//!   dengan faktor sementara `PX_PER_NOTCH` px per takik; sisa < 1 px dibawa di akumulator
//!   (dibuang di `finish_cleanup`), jadi gulir halus tidak hilang.
//! - F-5: kontrol/tuts/tombol yang tidak dipetakan dan `Input::MoveTo` (sementara) ->
//!   `Ok(())` + `unsupported_count`; `Err` hanya bila penyerahan ke OS gagal / izin hilang.
//! - Posting Quartz asinkron dan tidak bisa memastikan penerimaan aplikasi. Gerak
//!   beruntun membaca posisi Quartz saat ini, jadi delta berurutan dapat hilang; belum
//!   ada penjepitan ke layar dan rekonsiliasi (WS-20).

use crate::keymap::{self, TAG};
use std::collections::BTreeSet;
use std::ffi::c_void;
use std::io;
use tetituts::lease::{Control, Input};
use tetituts::ports::{InputSink, SinkCaps};
use tetituts::proto::MonitorInfo;

type Event = *mut c_void;
#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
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
    fn CGEventCreateScrollWheelEvent(source: *const c_void, units: u32, count: u32, ...) -> Event;
    fn CGEventGetLocation(event: Event) -> Point;
    fn CGEventSetIntegerValueField(event: Event, field: u32, value: i64);
    fn CGEventSetFlags(event: Event, flags: u64);
    fn CGEventPost(tap: u32, event: Event);
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(value: *const c_void);
}

/// Izin posting saat ini, tanpa meminta atau memunculkan dialog.
pub fn can_post() -> bool {
    unsafe { CGPreflightPostEventAccess() }
}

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
    },
    Motion {
        dx: i32,
        dy: i32,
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

/// Faktor sementara 1 takik (120/120) -> piksel; WS-20 mengukur dan menggantinya.
pub(crate) const PX_PER_NOTCH: i64 = 10;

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
            match keymap::mouse_button(b) {
                Some((button, down, up)) => Action::Button {
                    button,
                    kind: if matches!(input, Input::Down(_)) {
                        down
                    } else {
                        up
                    },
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
        // Sementara tidak didukung (sub-tugas 4); `caps().pointer_absolute == false`.
        Input::MoveTo { .. } => Action::Unsupported,
    }
}

fn held_keys(held: &BTreeSet<Control>) -> BTreeSet<u16> {
    held.iter()
        .filter_map(|c| match c {
            Control::Key(k) => Some(*k),
            Control::Button(_) => None,
        })
        .collect()
}

unsafe fn location() -> io::Result<Point> {
    let event = CGEventCreate(std::ptr::null());
    if event.is_null() {
        return Err(io::Error::other("CGEventCreate gagal"));
    }
    let point = CGEventGetLocation(event);
    CFRelease(event);
    Ok(point)
}

pub struct Sink {
    held: BTreeSet<Control>,
    monitors: Vec<MonitorInfo>,
    unsupported: u64,
    scroll_acc: ScrollAcc,
}

impl Sink {
    /// KONSTRUKTOR BEKU (K-8, WS-01). Panggil hanya setelah pengguna lokal mengizinkan
    /// sesi ini. `PermissionDenied` bila `CGPreflightPostEventAccess` false.
    pub fn arm() -> io::Result<Sink> {
        if !can_post() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "izin mengirim event input (Accessibility/Post Event) belum diberikan",
            ));
        }
        Ok(Sink::unarmed())
    }

    fn unarmed() -> Sink {
        Sink {
            held: BTreeSet::new(),
            monitors: Vec::new(),
            unsupported: 0,
            scroll_acc: (0, 0),
        }
    }

    /// Membuat event, menandai, dan memposting. `next` = himpunan tertahan SESUDAH aksi.
    fn post(&self, action: Action, next: &BTreeSet<Control>) -> io::Result<()> {
        if !can_post() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "izin mengirim event input hilang",
            ));
        }
        let event = unsafe {
            match action {
                Action::Key { code, down } => {
                    CGEventCreateKeyboardEvent(std::ptr::null(), code, down)
                }
                Action::Button { button, kind } => {
                    let p = location()?;
                    CGEventCreateMouseEvent(std::ptr::null(), kind, p, button)
                }
                Action::Motion { dx, dy } => {
                    let mut p = location()?;
                    p.x += f64::from(dx);
                    p.y += f64::from(dy);
                    let (kind, button) = if next.contains(&Control::Button(1)) {
                        (6, 0)
                    } else if next.contains(&Control::Button(2)) {
                        (7, 1)
                    } else if next.contains(&Control::Button(3)) {
                        (27, 2)
                    } else {
                        (5, 0)
                    };
                    let e = CGEventCreateMouseEvent(std::ptr::null(), kind, p, button);
                    if !e.is_null() {
                        // Delta mentah untuk aplikasi yang membacanya (bukan posisi).
                        CGEventSetIntegerValueField(e, 4, i64::from(dx));
                        CGEventSetIntegerValueField(e, 5, i64::from(dy));
                    }
                    e
                }
                Action::Scroll {
                    units,
                    wheel1,
                    wheel2,
                } => CGEventCreateScrollWheelEvent(std::ptr::null(), units, 2, wheel1, wheel2),
                Action::Noop | Action::Unsupported | Action::ScrollPending => return Ok(()),
            }
        };
        if event.is_null() {
            return Err(io::Error::other("pembuatan event Quartz gagal"));
        }
        unsafe {
            CGEventSetIntegerValueField(event, 42, TAG);
            CGEventSetFlags(event, keymap::modifier_flags(&held_keys(next)));
            CGEventPost(0, event);
            CFRelease(event);
        }
        Ok(())
    }

    fn apply(&mut self, input: Input) -> io::Result<()> {
        let mut acc = self.scroll_acc;
        let action = translate(input, &self.held, &mut acc);
        match action {
            Action::Noop => return Ok(()),
            Action::Unsupported => {
                self.unsupported += 1;
                return Ok(());
            }
            // Gulir yang belum mencapai satu piksel hanya menambah akumulator.
            Action::ScrollPending => {
                self.scroll_acc = acc;
                return Ok(());
            }
            _ => {}
        }
        let mut next = self.held.clone();
        match input {
            Input::Down(c) => {
                next.insert(c);
            }
            Input::Up(c) => {
                next.remove(&c);
            }
            _ => {}
        }
        self.post(action, &next)?;
        self.held = next;
        self.scroll_acc = acc;
        Ok(())
    }
}

impl InputSink for Sink {
    fn caps(&self) -> SinkCaps {
        SinkCaps {
            pointer_absolute: false,
            keyboard: true,
            buttons: true,
            scroll: true,
        }
    }

    fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
        self.monitors = monitors.to_vec();
    }

    fn dispatch(&mut self, input: Input) -> io::Result<()> {
        self.apply(input)
    }

    fn unsupported_count(&self) -> u64 {
        self.unsupported
    }

    fn cleanup_pending(&self) -> bool {
        !self.held.is_empty()
    }

    /// Melepas semua tuts/tombol yang masih tertahan. Yang gagal tetap tercatat agar bisa
    /// dicoba lagi; galat pertama dikembalikan setelah semuanya dicoba.
    fn finish_cleanup(&mut self) -> io::Result<()> {
        // Sisa gulir < 1 px dibuang agar tidak bocor ke lease berikutnya.
        self.scroll_acc = (0, 0);
        let pending: Vec<Control> = self.held.iter().copied().collect();
        let mut first_err = None;
        for c in pending {
            if let Err(e) = self.apply(Input::Up(c)) {
                first_err.get_or_insert(e);
            }
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    fn tr(input: Input, held: &[Control]) -> Action {
        let held: BTreeSet<Control> = held.iter().copied().collect();
        translate(input, &held, &mut (0, 0))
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
            Action::Button { button: 1, kind: 3 }
        );
        assert_eq!(
            tr(Input::Motion { dx: 3, dy: -4 }, &[]),
            Action::Motion { dx: 3, dy: -4 }
        );
    }

    #[test]
    fn unmapped_controls_and_moveto_are_unsupported_not_errors() {
        assert_eq!(
            tr(Input::Down(Control::Key(0xffff)), &[]),
            Action::Unsupported
        );
        assert_eq!(
            tr(Input::Down(Control::Button(4)), &[]),
            Action::Unsupported
        );
        assert_eq!(
            tr(
                Input::MoveTo {
                    monitor: 0,
                    x: 1,
                    y: 2
                },
                &[]
            ),
            Action::Unsupported
        );
        // Up tanpa Down milik kita: tidak ada efek, tidak dihitung.
        assert_eq!(tr(Input::Up(Control::Key(0x04)), &[]), Action::Noop);
    }

    #[test]
    fn wheel_unit_is_pixel() {
        let mut acc = (0, 0);
        let (units, _, _) = wheel_args(&mut acc, 0, 120).unwrap();
        assert_eq!(units, 0); // kCGScrollEventUnitPixel
    }

    #[test]
    fn one_notch_is_px_per_notch_pixels() {
        let mut acc = (0, 0);
        let px = PX_PER_NOTCH as i32;
        assert_eq!(wheel_args(&mut acc, 0, 120), Some((0, px, 0)));
        assert_eq!(acc, (0, 0));
        assert_eq!(wheel_args(&mut acc, 120, 0), Some((0, 0, px)));
        assert_eq!(acc, (0, 0));
    }

    #[test]
    fn fine_steps_accumulate_and_carry_remainder() {
        let mut acc = (0, 0);
        // 1/120 takik = PX/120 px: belum cukup satu piksel.
        assert_eq!(wheel_args(&mut acc, 0, 1), None);
        assert_ne!(acc, (0, 0));
        // 12 langkah 1/120 = 1 px (PX_PER_NOTCH = 10): piksel pertama keluar tepat di sana.
        let mut emitted = 0;
        let mut acc = (0, 0);
        for _ in 0..120 {
            if let Some((_, w1, _)) = wheel_args(&mut acc, 0, 1) {
                emitted += w1;
            }
        }
        assert_eq!(emitted, PX_PER_NOTCH as i32);
        assert_eq!(acc, (0, 0));
        // Sisa dibawa: 50 + 50 + 50 (1/120) = 1500/120 -> 12 px, sisa 60.
        let mut acc = (0, 0);
        assert_eq!(wheel_args(&mut acc, 0, 50), Some((0, 4, 0)));
        assert_eq!(wheel_args(&mut acc, 0, 50), Some((0, 4, 0)));
        assert_eq!(wheel_args(&mut acc, 0, 50), Some((0, 4, 0)));
        assert_eq!(acc.1, 60);
    }

    #[test]
    fn wheel_sign_and_axes_positions() {
        let mut acc = (0, 0);
        let px = PX_PER_NOTCH as i32;
        // Negatif membawa tanda dan sisa negatif.
        assert_eq!(wheel_args(&mut acc, 0, -120), Some((0, -px, 0)));
        assert_eq!(wheel_args(&mut acc, -120, 0), Some((0, 0, -px)));
        // y = wheel1 (vertikal), x = wheel2 (horizontal).
        assert_eq!(wheel_args(&mut acc, 240, 120), Some((0, px, 2 * px)));
        let mut acc = (0, 0);
        assert_eq!(wheel_args(&mut acc, 0, -50), Some((0, -4, 0)));
        assert_eq!(acc.1, -20);
    }

    #[test]
    fn wheel_zero_is_none() {
        let mut acc = (0, 0);
        assert_eq!(wheel_args(&mut acc, 0, 0), None);
        assert_eq!(acc, (0, 0));
        // Huge delta tidak meluap.
        assert!(wheel_args(&mut acc, i32::MAX, i32::MIN).is_some());
    }

    #[test]
    fn finish_cleanup_discards_scroll_remainder() {
        let mut sink = Sink::unarmed();
        sink.dispatch(Input::Scroll { dx: 1, dy: 1 }).unwrap();
        assert_ne!(sink.scroll_acc, (0, 0));
        assert!(sink.finish_cleanup().is_ok());
        assert_eq!(sink.scroll_acc, (0, 0));
    }

    #[test]
    fn dispatch_of_unsupported_input_counts_without_posting() {
        // Tidak memposting event nyata: semuanya berhenti sebelum `post`.
        let mut sink = Sink::unarmed();
        sink.dispatch(Input::Down(Control::Key(0xffff))).unwrap();
        sink.dispatch(Input::Down(Control::Button(4))).unwrap();
        sink.dispatch(Input::MoveTo {
            monitor: 0,
            x: 0,
            y: 0,
        })
        .unwrap();
        sink.dispatch(Input::Up(Control::Key(0x04))).unwrap();
        sink.dispatch(Input::Scroll { dx: 10, dy: 10 }).unwrap();
        assert_eq!(sink.unsupported_count(), 3);
        assert!(!sink.cleanup_pending());
        assert_eq!(sink.scroll_acc, (100, 100));
        assert!(sink.finish_cleanup().is_ok());
    }

    #[test]
    fn caps_are_honest() {
        let caps = Sink::unarmed().caps();
        assert!(!caps.pointer_absolute && caps.keyboard && caps.buttons && caps.scroll);
    }

    #[test]
    fn arm_is_fail_closed_without_permission() {
        if !can_post() {
            let err = Sink::arm().err().expect("harus gagal");
            assert_eq!(err.kind(), ErrorKind::PermissionDenied);
        } else {
            // Izin ada: arm berhasil (tanpa memposting event).
            assert!(Sink::arm().is_ok());
        }
    }

    #[test]
    fn held_set_tracks_only_controls_that_were_posted() {
        // Tanpa izin: Down yang gagal tidak boleh tercatat tertahan; Up tanpa pemilik = Ok.
        if !can_post() {
            let mut sink = Sink::unarmed();
            let err = sink.dispatch(Input::Down(Control::Key(0x04))).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::PermissionDenied);
            assert!(!sink.cleanup_pending());
            assert!(sink.dispatch(Input::Up(Control::Key(0x04))).is_ok());
        } else {
            eprintln!("dilewati: izin posting ada");
        }
    }
}
