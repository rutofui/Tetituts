//! Injeksi input Wayland: portal RemoteDesktop (ashpd) + libei sebagai SENDER (reis). WS-72 S-INJ.
//!
//! KONSTRUKTOR BEKU: `wayland::inject::Sink::arm() -> io::Result<Sink>`  (impl `InputSink`)
//!
//! Struktur: inti MURNI di berkas ini (tanpa cfg, dites di host): penerjemah `Input` -> [`Cmd`],
//! penentuan kemampuan dari deskripsi device + monitor ([`avail_from`]), denormalisasi `MoveTo`,
//! pelacakan tuts tertahan, perilaku sebelum-siap/setelah-tutup. Sesi portal + soket ei ada di
//! `inject/os.rs` (hanya Linux), di balik trait [`Link`].
//!
//! Aturan:
//! - `arm()` tidak memblokir dan tidak membuka dialog di utas pemanggil: utas pekerja membuat sesi
//!   portal (dialog RemoteDesktop muncul di sana). Sebelum sesi siap `dispatch` = `Ok` + hitung.
//! - `caps()` final setelah sesi berdiri; sebelum itu semua `false`. `pointer_absolute` true
//!   HANYA bila ada device pointer_absolute yang `resumed` dan region-nya menutupi SEMUA monitor
//!   dari `set_monitors` (KT-2 A1; A2..A4 -> false, engine memakai `Motion`).
//! - `dispatch` tidak memblokir: menulis ke buffer soket ei non-blok. Kontrol tak didukung/tak
//!   terpetakan: `Ok` + hitung. `Err` hanya bila sesi ditutup setelah pernah siap
//!   (`PermissionDenied`/`BrokenPipe`/`Other`) atau device dijeda compositor (KT-2 A5, `Other`).
//! - T-6/KT-7: TIDAK ada pengulangan tuts; klien Wayland mengulang sendiri dari
//!   `wl_keyboard.repeat_info`, compositor hanya menerima satu `Down`.
//! - `Motion` = delta logis ke `ei_pointer.motion_relative` tanpa skala tambahan.

// Di non-Linux hanya `NullLink` yang memakai inti ini; sisanya dipakai lapisan OS dan tes.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::x11::held::{cleanup_pending, release_all};
use std::collections::BTreeMap;
use std::io;
use tetituts::layout::denormalize;
use tetituts::lease::{Control, Input};
use tetituts::ports::{InputSink, RemoteInputStatus, SinkCaps};
use tetituts::proto::MonitorInfo;

#[cfg(target_os = "linux")]
mod os;

// ---------------------------------------------------------------- inti murni

/// Perintah ei abstrak (satu `Input` menghasilkan paling banyak satu; lapisan OS menambah `frame`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Cmd {
    Key {
        code: u32,
        press: bool,
    },
    Button {
        code: u32,
        press: bool,
    },
    Motion {
        dx: f32,
        dy: f32,
    },
    Absolute {
        x: f32,
        y: f32,
    },
    /// `scroll_discrete` libei (120 = satu takik; arah libei).
    Scroll {
        dx: i32,
        dy: i32,
    },
}

/// Persegi logis (region device ei atau monitor).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    fn contains(&self, inner: &Rect) -> bool {
        let (x, y) = (i64::from(self.x), i64::from(self.y));
        let (ix, iy) = (i64::from(inner.x), i64::from(inner.y));
        ix >= x
            && iy >= y
            && ix + i64::from(inner.w) <= x + i64::from(self.w)
            && iy + i64::from(inner.h) <= y + i64::from(self.h)
    }
}

/// Deskripsi satu device ei (hasil `DeviceAdded` + `Resumed`/`Paused`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DeviceDesc {
    pub resumed: bool,
    pub keyboard: bool,
    pub pointer: bool,
    pub pointer_absolute: bool,
    pub button: bool,
    pub scroll: bool,
    pub regions: Vec<Rect>,
}

/// Apa yang benar-benar dapat dikirim saat ini.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Avail {
    pub keyboard: bool,
    pub button: bool,
    pub scroll: bool,
    pub pointer: bool,
    pub absolute: bool,
}

impl Avail {
    fn sink_caps(self) -> SinkCaps {
        SinkCaps {
            pointer_absolute: self.absolute,
            keyboard: self.keyboard,
            buttons: self.button,
            scroll: self.scroll,
        }
    }
}

/// Hanya device `resumed` yang dihitung. Absolut: tiap monitor harus termuat penuh dalam salah satu
/// region device absolut (semua-atau-tidak, KT-2 A4); tanpa monitor -> false.
pub(crate) fn avail_from(devices: &[DeviceDesc], monitors: &[MonitorInfo]) -> Avail {
    let live = || devices.iter().filter(|d| d.resumed);
    let absolute = !monitors.is_empty()
        && monitors.iter().all(|m| {
            let mon = Rect {
                x: m.x,
                y: m.y,
                w: m.w,
                h: m.h,
            };
            m.w > 0
                && m.h > 0
                && live().any(|d| d.pointer_absolute && d.regions.iter().any(|r| r.contains(&mon)))
        });
    Avail {
        keyboard: live().any(|d| d.keyboard),
        button: live().any(|d| d.button),
        scroll: live().any(|d| d.scroll),
        pointer: live().any(|d| d.pointer),
        absolute,
    }
}

/// Tahap sesi sink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Sesi belum berdiri (dialog portal/handshake berjalan) atau tak pernah berdiri.
    Pending,
    /// Keyboard, relative pointer and buttons are all available.
    Ready,
    /// A previously usable session lost a required device.
    Paused,
    /// Sesi berakhir. `established` = pernah berdiri.
    Closed {
        kind: io::ErrorKind,
        established: bool,
    },
}

impl Phase {
    fn status(self) -> RemoteInputStatus {
        match self {
            Self::Pending => RemoteInputStatus::Starting,
            Self::Paused => RemoteInputStatus::Paused,
            Self::Ready => RemoteInputStatus::Ready,
            Self::Closed {
                kind: io::ErrorKind::PermissionDenied,
                ..
            } => RemoteInputStatus::PermissionDenied,
            Self::Closed {
                kind: io::ErrorKind::Unsupported,
                ..
            } => RemoteInputStatus::Unsupported,
            Self::Closed { .. } => RemoteInputStatus::Failed,
        }
    }
}

/// Sambungan ke sesi ei (lapisan OS atau tiruan tes).
pub(crate) trait Link: Send {
    fn phase(&self) -> Phase;
    fn avail(&self, monitors: &[MonitorInfo]) -> Avail;
    /// Kirim satu perintah (+ `frame`, flush non-blok).
    fn send(&mut self, cmd: Cmd) -> io::Result<()>;
}

/// Pemetaan tabel (disuntikkan agar tes murni tidak bergantung isi tabel keymap).
#[derive(Clone, Copy)]
pub(crate) struct Mapping {
    pub key: fn(u16) -> Option<u32>,
    pub button: fn(u16) -> Option<u32>,
    pub scroll: fn(i32, i32) -> (i32, i32),
}

impl Mapping {
    fn keymap() -> Mapping {
        use super::keymap as k;
        Mapping {
            key: k::usage_to_evdev,
            button: k::button_to_evdev,
            scroll: k::scroll_to_ei,
        }
    }
}

pub(crate) struct Core<L: Link> {
    link: L,
    map: Mapping,
    monitors: Vec<MonitorInfo>,
    /// Kontrol tertahan -> kode evdev.
    held: BTreeMap<Control, u32>,
    unsupported: u64,
}

fn press_cmd(control: Control, code: u32, press: bool) -> Cmd {
    match control {
        Control::Key(_) => Cmd::Key { code, press },
        Control::Button(_) => Cmd::Button { code, press },
    }
}

impl<L: Link> Core<L> {
    pub(crate) fn new(link: L, map: Mapping) -> Self {
        Core {
            link,
            map,
            monitors: Vec::new(),
            held: BTreeMap::new(),
            unsupported: 0,
        }
    }

    pub(crate) fn caps(&self) -> SinkCaps {
        match self.link.phase() {
            Phase::Ready => self.link.avail(&self.monitors).sink_caps(),
            _ => SinkCaps::default(),
        }
    }

    pub(crate) fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
        self.monitors = monitors.to_vec();
    }

    fn closed_err(kind: io::ErrorKind) -> io::Error {
        io::Error::new(kind, "wayland input: sesi RemoteDesktop/EIS ditutup")
    }

    /// Cek tahap; `Ok(true)` = boleh kirim, `Ok(false)` = tangani sebagai belum siap (hitung).
    fn ready(&mut self) -> io::Result<bool> {
        match self.link.phase() {
            Phase::Ready => Ok(true),
            Phase::Pending => Ok(false),
            Phase::Paused => Err(io::Error::other(
                "Wayland input: the compositor paused the EI device",
            )),
            Phase::Closed {
                kind,
                established: true,
            } => Err(Self::closed_err(kind)),
            Phase::Closed {
                established: false, ..
            } => Ok(false),
        }
    }

    pub(crate) fn dispatch(&mut self, input: Input) -> io::Result<()> {
        // Once the EIS connection is gone the compositor drops its devices,
        // including held keys. A retrying lease must be able to acknowledge
        // those releases before a new permission request can be made.
        if matches!(input, Input::Up(_)) && matches!(self.link.phase(), Phase::Closed { .. }) {
            self.held.clear();
            return Ok(());
        }
        if !self.ready()? {
            self.unsupported += 1;
            return Ok(());
        }
        let avail = self.link.avail(&self.monitors);
        match input {
            Input::Down(control) => {
                if self.held.contains_key(&control) {
                    return Ok(());
                }
                let Some(code) = self.code_for(control, avail) else {
                    self.unsupported += 1;
                    return Ok(());
                };
                self.link.send(press_cmd(control, code, true))?;
                self.held.insert(control, code);
            }
            Input::Up(control) => {
                if let Some(&code) = self.held.get(&control) {
                    self.link.send(press_cmd(control, code, false))?;
                    self.held.remove(&control);
                }
            }
            Input::Motion { dx, dy } => {
                if !avail.pointer {
                    self.unsupported += 1;
                } else if dx != 0 || dy != 0 {
                    self.link.send(Cmd::Motion {
                        dx: dx as f32,
                        dy: dy as f32,
                    })?;
                }
            }
            Input::Scroll { dx, dy } => {
                let (dx, dy) = (self.map.scroll)(dx, dy);
                if !avail.scroll {
                    self.unsupported += 1;
                } else if dx != 0 || dy != 0 {
                    self.link.send(Cmd::Scroll { dx, dy })?;
                }
            }
            Input::MoveTo { monitor, x, y } => {
                let Some(m) = self
                    .monitors
                    .get(usize::from(monitor))
                    .filter(|_| avail.absolute)
                else {
                    self.unsupported += 1;
                    return Ok(());
                };
                let px = i64::from(m.x) + i64::from(denormalize(x, m.w));
                let py = i64::from(m.y) + i64::from(denormalize(y, m.h));
                self.link.send(Cmd::Absolute {
                    x: px as f32,
                    y: py as f32,
                })?;
            }
        }
        Ok(())
    }

    fn code_for(&self, control: Control, avail: Avail) -> Option<u32> {
        match control {
            Control::Key(u) if avail.keyboard => (self.map.key)(u),
            Control::Button(b) if avail.button => (self.map.button)(b),
            _ => None,
        }
    }

    pub(crate) fn unsupported_count(&self) -> u64 {
        self.unsupported
    }

    /// Setelah sesi ditutup tak ada lagi yang bisa dilepas (compositor melepas tuts saat EIS putus).
    pub(crate) fn cleanup_pending(&self) -> bool {
        if matches!(self.link.phase(), Phase::Closed { .. }) {
            return false;
        }
        cleanup_pending(None, &self.held)
    }

    pub(crate) fn finish_cleanup(&mut self) -> io::Result<()> {
        if matches!(self.link.phase(), Phase::Closed { .. }) {
            self.held.clear();
            return Ok(());
        }
        let link = &mut self.link;
        release_all(&mut self.held, |control, code| {
            link.send(press_cmd(control, code, false))
        })
    }
}

impl<L: Link> Drop for Core<L> {
    fn drop(&mut self) {
        // Upaya terbaik: jangan tinggalkan tuts/tombol tertahan di compositor.
        let _ = self.finish_cleanup();
    }
}

// ---------------------------------------------------------------- Sink

/// Tanpa sesi (non-Linux): selalu `Pending`, jadi caps false dan `dispatch` = `Ok` + hitung.
#[cfg(not(target_os = "linux"))]
struct NullLink;

#[cfg(not(target_os = "linux"))]
impl Link for NullLink {
    fn phase(&self) -> Phase {
        Phase::Pending
    }
    fn avail(&self, _: &[MonitorInfo]) -> Avail {
        Avail::default()
    }
    fn send(&mut self, _: Cmd) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

#[cfg(target_os = "linux")]
type DefaultLink = os::OsLink;
#[cfg(not(target_os = "linux"))]
type DefaultLink = NullLink;

pub struct Sink {
    core: Core<DefaultLink>,
    #[cfg(target_os = "linux")]
    clipboard: Option<super::clipboard::portal::Client>,
}

impl Sink {
    /// Tidak memblokir dan tidak membuka dialog di utas pemanggil (Linux: utas pekerja membuat
    /// sesi portal). Satu percobaan per `arm()`; gagal/ditolak -> caps tetap false.
    pub fn arm() -> io::Result<Sink> {
        #[cfg(target_os = "linux")]
        let link = os::OsLink::spawn(None)?;
        #[cfg(not(target_os = "linux"))]
        let link = NullLink;
        Ok(Sink {
            core: Core::new(link, Mapping::keymap()),
            #[cfg(target_os = "linux")]
            clipboard: None,
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn arm_with_clipboard(
        clipboard: Option<super::clipboard::portal::Client>,
    ) -> io::Result<Self> {
        Ok(Self {
            core: Core::new(os::OsLink::spawn(clipboard.clone())?, Mapping::keymap()),
            clipboard,
        })
    }
}

impl InputSink for Sink {
    #[cfg(target_os = "linux")]
    fn remote_input_status(&self) -> Option<RemoteInputStatus> {
        Some(self.core.link.phase().status())
    }

    #[cfg(target_os = "linux")]
    fn retry_remote_input(&mut self) -> io::Result<()> {
        if !self.core.link.phase().status().can_retry() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        // The compositor released the previous EIS session. Never replay
        // its key state or clipboard selection into a fresh grant.
        self.core.finish_cleanup()?;
        self.core.link = os::OsLink::spawn(self.clipboard.clone())?;
        Ok(())
    }

    fn caps(&self) -> SinkCaps {
        self.core.caps()
    }

    fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
        self.core.set_monitors(monitors);
    }

    fn dispatch(&mut self, input: Input) -> io::Result<()> {
        self.core.dispatch(input)
    }

    fn unsupported_count(&self) -> u64 {
        self.core.unsupported_count()
    }

    fn cleanup_pending(&self) -> bool {
        self.core.cleanup_pending()
    }

    fn finish_cleanup(&mut self) -> io::Result<()> {
        self.core.finish_cleanup()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn only_a_closed_remote_session_is_retryable() {
        for phase in [Phase::Pending, Phase::Ready, Phase::Paused] {
            assert!(!phase.status().can_retry());
        }
        for established in [false, true] {
            let closed = |kind| Phase::Closed { kind, established }.status();
            assert_eq!(
                closed(io::ErrorKind::PermissionDenied),
                RemoteInputStatus::PermissionDenied
            );
            assert_eq!(closed(io::ErrorKind::BrokenPipe), RemoteInputStatus::Failed);
            assert_eq!(
                closed(io::ErrorKind::Unsupported),
                RemoteInputStatus::Unsupported
            );
            assert!(!closed(io::ErrorKind::Unsupported).can_retry());
            assert!(closed(io::ErrorKind::TimedOut).can_retry());
        }
    }

    #[derive(Clone)]
    struct Fake {
        phase: Arc<Mutex<Phase>>,
        avail: Avail,
        sent: Arc<Mutex<Vec<Cmd>>>,
        fail: Arc<Mutex<bool>>,
    }

    impl Link for Fake {
        fn phase(&self) -> Phase {
            *self.phase.lock().unwrap()
        }
        fn avail(&self, _: &[MonitorInfo]) -> Avail {
            self.avail
        }
        fn send(&mut self, cmd: Cmd) -> io::Result<()> {
            if *self.fail.lock().unwrap() {
                return Err(io::Error::other("gagal"));
            }
            self.sent.lock().unwrap().push(cmd);
            Ok(())
        }
    }

    fn map() -> Mapping {
        Mapping {
            key: |u| (u == 4).then_some(30),
            button: |b| (b == 1).then_some(0x110),
            scroll: |dx, dy| (-dx, -dy),
        }
    }

    const ALL: Avail = Avail {
        keyboard: true,
        button: true,
        scroll: true,
        pointer: true,
        absolute: true,
    };

    fn mon(id: &str, x: i32, y: i32, w: u32, h: u32) -> MonitorInfo {
        MonitorInfo {
            id: id.into(),
            x,
            y,
            w,
            h,
            scale_milli: 1000,
            primary: false,
        }
    }

    fn core(phase: Phase, avail: Avail) -> (Core<Fake>, Fake) {
        let fake = Fake {
            phase: Arc::new(Mutex::new(phase)),
            avail,
            sent: Arc::default(),
            fail: Arc::default(),
        };
        (Core::new(fake.clone(), map()), fake)
    }

    fn dev(f: impl FnOnce(&mut DeviceDesc)) -> DeviceDesc {
        let mut d = DeviceDesc {
            resumed: true,
            ..Default::default()
        };
        f(&mut d);
        d
    }

    fn rect(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn avail_ignores_paused_devices() {
        let d = dev(|d| {
            d.resumed = false;
            d.keyboard = true;
        });
        assert_eq!(avail_from(&[d], &[]), Avail::default());
    }

    #[test]
    fn avail_absolute_needs_all_monitors_covered() {
        let monitors = [mon("a", 0, 0, 1920, 1080), mon("b", 1920, 0, 1280, 720)];
        let abs = |regions| {
            dev(|d| {
                d.pointer_absolute = true;
                d.regions = regions;
            })
        };
        // A1: region per monitor.
        let full = abs(vec![rect(0, 0, 1920, 1080), rect(1920, 0, 1280, 720)]);
        assert!(avail_from(&[full], &monitors).absolute);
        // A4: hanya sebagian monitor.
        let part = abs(vec![rect(0, 0, 1920, 1080)]);
        assert!(!avail_from(&[part], &monitors).absolute);
        // Region lebih kecil dari monitor tidak menutupi.
        let small = abs(vec![rect(0, 0, 1900, 1080), rect(1920, 0, 1280, 720)]);
        assert!(!avail_from(&[small], &monitors).absolute);
        // A3: hanya relatif.
        let rel = dev(|d| d.pointer = true);
        let a = avail_from(&[rel], &monitors);
        assert!(a.pointer && !a.absolute);
        // Tanpa monitor: bawaan false.
        let any = abs(vec![rect(0, 0, 100, 100)]);
        assert!(!avail_from(&[any], &[]).absolute);
        // Monitor kosong tidak dihitung tertutup.
        let any = abs(vec![rect(0, 0, 100, 100)]);
        assert!(!avail_from(&[any], &[mon("z", 0, 0, 0, 0)]).absolute);
    }

    #[test]
    fn avail_collects_capabilities_across_devices() {
        let kb = dev(|d| d.keyboard = true);
        let ptr = dev(|d| {
            d.pointer = true;
            d.button = true;
            d.scroll = true;
        });
        let a = avail_from(&[kb, ptr], &[]);
        assert_eq!(
            a,
            Avail {
                keyboard: true,
                button: true,
                scroll: true,
                pointer: true,
                absolute: false
            }
        );
    }

    #[test]
    fn caps_false_until_ready_and_follow_avail() {
        let (mut c, f) = core(Phase::Pending, ALL);
        assert_eq!(c.caps(), SinkCaps::default());
        *f.phase.lock().unwrap() = Phase::Ready;
        assert_eq!(
            c.caps(),
            SinkCaps {
                pointer_absolute: true,
                keyboard: true,
                buttons: true,
                scroll: true
            }
        );
        *f.phase.lock().unwrap() = Phase::Paused;
        assert_eq!(c.caps(), SinkCaps::default());
        c.set_monitors(&[]);
    }

    #[test]
    fn before_ready_counts_and_never_errs() {
        for phase in [
            Phase::Pending,
            Phase::Closed {
                kind: io::ErrorKind::PermissionDenied,
                established: false,
            },
        ] {
            let (mut c, f) = core(phase, ALL);
            c.dispatch(Input::Down(Control::Key(4))).unwrap();
            c.dispatch(Input::Motion { dx: 1, dy: 1 }).unwrap();
            assert_eq!(c.unsupported_count(), 2);
            assert!(f.sent.lock().unwrap().is_empty());
            assert!(!c.cleanup_pending());
        }
    }

    #[test]
    fn closed_after_established_errs_and_clears_held() {
        let (mut c, f) = core(Phase::Ready, ALL);
        c.dispatch(Input::Down(Control::Key(4))).unwrap();
        assert!(c.cleanup_pending());
        *f.phase.lock().unwrap() = Phase::Closed {
            kind: io::ErrorKind::PermissionDenied,
            established: true,
        };
        let e = c.dispatch(Input::Motion { dx: 1, dy: 0 }).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(!c.cleanup_pending());
        c.finish_cleanup().unwrap();
        assert_eq!(f.sent.lock().unwrap().len(), 1); // hanya press awal
    }

    #[test]
    fn compositor_disconnection_completes_pending_key_ups() {
        let (mut c, f) = core(Phase::Ready, ALL);
        for control in [Control::Key(4), Control::Button(1)] {
            c.dispatch(Input::Down(control)).unwrap();
        }
        *f.phase.lock().unwrap() = Phase::Closed {
            kind: io::ErrorKind::BrokenPipe,
            established: true,
        };
        for control in [Control::Key(4), Control::Button(1)] {
            c.dispatch(Input::Up(control)).unwrap();
        }
        assert!(c.held.is_empty());
        assert!(!c.cleanup_pending());
        assert!(c.dispatch(Input::Down(Control::Key(4))).is_err());
        assert_eq!(f.sent.lock().unwrap().len(), 2);
    }

    #[test]
    fn paused_errs_other() {
        let (mut c, _f) = core(Phase::Paused, ALL);
        let e = c.dispatch(Input::Motion { dx: 1, dy: 0 }).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Other);
    }

    #[test]
    fn keys_buttons_track_held_and_cleanup() {
        let (mut c, f) = core(Phase::Ready, ALL);
        c.dispatch(Input::Down(Control::Key(4))).unwrap();
        c.dispatch(Input::Down(Control::Key(4))).unwrap(); // ganda: diabaikan
        c.dispatch(Input::Down(Control::Button(1))).unwrap();
        assert!(c.cleanup_pending());
        c.dispatch(Input::Up(Control::Key(4))).unwrap();
        c.dispatch(Input::Up(Control::Key(4))).unwrap(); // tak tertahan: diabaikan
        assert!(c.cleanup_pending());
        c.finish_cleanup().unwrap();
        assert!(!c.cleanup_pending());
        assert_eq!(
            *f.sent.lock().unwrap(),
            [
                Cmd::Key {
                    code: 30,
                    press: true
                },
                Cmd::Button {
                    code: 0x110,
                    press: true
                },
                Cmd::Key {
                    code: 30,
                    press: false
                },
                Cmd::Button {
                    code: 0x110,
                    press: false
                },
            ]
        );
        assert_eq!(c.unsupported_count(), 0);
    }

    #[test]
    fn unmapped_or_unavailable_controls_count() {
        let (mut c, f) = core(Phase::Ready, ALL);
        c.dispatch(Input::Down(Control::Key(999))).unwrap();
        c.dispatch(Input::Down(Control::Button(9))).unwrap();
        assert_eq!(c.unsupported_count(), 2);
        assert!(!c.cleanup_pending());
        assert!(f.sent.lock().unwrap().is_empty());

        let (mut c, f) = core(Phase::Ready, Avail::default());
        for i in [
            Input::Down(Control::Key(4)),
            Input::Down(Control::Button(1)),
            Input::Motion { dx: 1, dy: 1 },
            Input::Scroll { dx: 0, dy: 120 },
            Input::MoveTo {
                monitor: 0,
                x: 1,
                y: 1,
            },
        ] {
            c.dispatch(i).unwrap();
        }
        assert_eq!(c.unsupported_count(), 5);
        assert!(f.sent.lock().unwrap().is_empty());
    }

    #[test]
    fn up_failure_keeps_held_for_retry() {
        let (mut c, f) = core(Phase::Ready, ALL);
        c.dispatch(Input::Down(Control::Key(4))).unwrap();
        *f.fail.lock().unwrap() = true;
        assert!(c.dispatch(Input::Up(Control::Key(4))).is_err());
        assert!(c.finish_cleanup().is_err());
        assert!(c.cleanup_pending());
        *f.fail.lock().unwrap() = false;
        c.finish_cleanup().unwrap();
        assert!(!c.cleanup_pending());
    }

    #[test]
    fn motion_scroll_and_zero_deltas() {
        let (mut c, f) = core(Phase::Ready, ALL);
        c.dispatch(Input::Motion { dx: -3, dy: 7 }).unwrap();
        c.dispatch(Input::Motion { dx: 0, dy: 0 }).unwrap();
        c.dispatch(Input::Scroll { dx: 0, dy: 120 }).unwrap();
        c.dispatch(Input::Scroll { dx: 0, dy: 0 }).unwrap();
        assert_eq!(
            *f.sent.lock().unwrap(),
            [
                Cmd::Motion { dx: -3.0, dy: 7.0 },
                Cmd::Scroll { dx: 0, dy: -120 },
            ]
        );
        assert_eq!(c.unsupported_count(), 0);
    }

    #[test]
    fn move_to_denormalizes_into_monitor_region() {
        let (mut c, f) = core(Phase::Ready, ALL);
        c.set_monitors(&[mon("a", 0, 0, 1920, 1080), mon("b", 1920, -100, 1281, 721)]);
        c.dispatch(Input::MoveTo {
            monitor: 1,
            x: 65535,
            y: 0,
        })
        .unwrap();
        c.dispatch(Input::MoveTo {
            monitor: 0,
            x: 0,
            y: 65535,
        })
        .unwrap();
        c.dispatch(Input::MoveTo {
            monitor: 2,
            x: 1,
            y: 1,
        })
        .unwrap(); // indeks liar
        assert_eq!(
            *f.sent.lock().unwrap(),
            [
                Cmd::Absolute {
                    x: 3200.0,
                    y: -100.0
                },
                Cmd::Absolute { x: 0.0, y: 1079.0 },
            ]
        );
        assert_eq!(c.unsupported_count(), 1);
    }

    #[test]
    fn move_to_without_absolute_counts() {
        let a = Avail {
            absolute: false,
            ..ALL
        };
        let (mut c, f) = core(Phase::Ready, a);
        c.set_monitors(&[mon("a", 0, 0, 100, 100)]);
        c.dispatch(Input::MoveTo {
            monitor: 0,
            x: 5,
            y: 5,
        })
        .unwrap();
        assert_eq!(c.unsupported_count(), 1);
        assert!(f.sent.lock().unwrap().is_empty());
    }

    #[test]
    fn drop_releases_held() {
        let (mut c, f) = core(Phase::Ready, ALL);
        c.dispatch(Input::Down(Control::Key(4))).unwrap();
        drop(c);
        assert_eq!(
            f.sent.lock().unwrap().last(),
            Some(&Cmd::Key {
                code: 30,
                press: false
            })
        );
    }

    // Di Linux `arm()` memulai sesi portal sungguhan (dialog bila ada desktop); tes hanya non-Linux.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn sink_arm_is_nonblocking_and_inert_without_session() {
        let mut s = Sink::arm().unwrap();
        // Tanpa portal/ei (host/CI): caps false, dispatch Ok + hitung.
        assert_eq!(s.caps(), SinkCaps::default());
        s.set_monitors(&[]);
        s.dispatch(Input::Down(Control::Key(4))).unwrap();
        assert_eq!(s.unsupported_count(), 1);
        assert!(!s.cleanup_pending());
        s.finish_cleanup().unwrap();
    }

    #[test]
    fn rect_containment_uses_wide_math() {
        let big = rect(i32::MIN, i32::MIN, u32::MAX, u32::MAX);
        assert!(big.contains(&rect(0, 0, 10, 10)));
        assert!(!rect(0, 0, 10, 10).contains(&rect(5, 5, 10, 10)));
    }
}
