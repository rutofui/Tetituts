//! Injeksi input X11 lewat XTEST (salinan `desktop/src/x11_input.rs::X11Input` dibungkus `InputSink`, K-1).
//! Pemanggil memegang otorisasi lokal dan memvalidasi lease sebelum dispatch. Permintaan bertanda
//! `check` sinkron: server X yang macet dapat menunda dispatch dan pembersihan lease; koneksi
//! terputus dapat membuat pengiriman sebuah event tak diketahui.
//!
//! Aturan K-1/F-5: `MoveTo{monitor,x,y}` (0..=65535 per monitor, `monitor` = indeks pada daftar
//! `set_monitors`) -> `layout::denormalize` ke ruang logis `MonitorInfo` -> piksel root
//! (`x * scale_milli / 1000`; di X11 skala lazimnya 1000) -> XTEST `MotionNotify` absolut pada
//! jendela root; monitor/indeks tak dikenal (termasuk daftar kosong) -> `Ok(())` + `unsupported_count`
//! (sama dengan macOS). Pelepasan tuts/tombol tertahan (cleanup DAN `Drop`) SELALU lewat
//! `held::release_all` (K71-01).
//! Pengulangan tuts: server X mengulang sendiri tuts yang ditahan lewat XTEST (dibuktikan
//! `xvfb_inject_r2_server_repeats_held_key`), jadi `Sink` TIDAK memasang `repeat::Repeater` (akan ganda).
//! Kontrol/tuts tak terpetakan -> `Ok(())` + hitung (BUKAN `Err`); scroll 1/120 takik lewat
//! `scroll::ScrollAccum`. Penolakan XWayland / display non-lokal / sesi bukan X11 asli dipertahankan
//! (`arm` -> `Unsupported`).
//!
//! KONSTRUKTOR BEKU: `x11::inject::Sink::arm() -> io::Result<Sink>`  (impl `InputSink`)

use super::held::{cleanup_pending, release_all};
use super::keymap::{key_name, logical_button};
use super::scroll::ScrollAccum;
use super::{local_display, motion_delta};
use std::collections::BTreeMap;
use std::env;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tetituts::layout::denormalize;
use tetituts::lease::{Control, Input};
use tetituts::ports::{InputSink, SinkCaps};
use tetituts::proto::MonitorInfo;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{ConnectionExt as _, Device};
use x11rb::protocol::xkb::{ConnectionExt as _, NameDetail, ID};
use x11rb::protocol::xproto::{
    ConnectionExt as _, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, KEY_PRESS_EVENT,
    KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

/// Tenggat (ms monotonik sejak `base()`) penanda "proses ini baru/sedang menyuntik lewat XTEST".
/// Capture membuang event slave XTEST selama penanda aktif (paritas TAG macOS/Windows, GF-X11.2).
/// ponytail: berbasis jendela waktu, bukan penanda per event (XI2 raw tak membawa asal XTEST).
/// Injeksi XTEST klien lain (xdotool, onboard) dalam jendela yang sama ikut terbuang, dan satu
/// penanda global mengandaikan satu `Sink` hidup (yang kedua menimpa tenggat yang pertama);
/// ganti ke penghitung per `Sink` bila perlu. Arah sebaliknya juga mungkin: penanda dinilai saat
/// capture MEMPROSES event, jadi bila utas capture tertinggal > ekor (beban berat/swap), injeksi
/// terakhir sendiri bisa tercapture ulang (uji di Xorg nyata dengan beban: GF-X11.2).
/// Penanda SENGAJA tidak ditahan selama tuts tertahan: raw XI2 tidak
/// membawa autorepeat server, dan tiap Down/Up sendiri sudah ditandai sebelum dikirim.
static OWN_INJECTION_UNTIL: AtomicU64 = AtomicU64::new(0);
/// Perpanjangan sesudah injeksi terakhir (pengiriman event X ke klien capture tidak serentak).
const OWN_INJECTION_TAIL: Duration = Duration::from_millis(200);

fn base() -> Instant {
    static BASE: OnceLock<Instant> = OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

fn now_ms() -> u64 {
    u64::try_from(base().elapsed().as_millis()).unwrap_or(u64::MAX - 1)
}

/// Tenggat penanda: `now + ekor`.
pub(crate) fn injection_deadline(now: u64) -> u64 {
    now.saturating_add(OWN_INJECTION_TAIL.as_millis() as u64)
}

pub(crate) fn injection_active(deadline: u64, now: u64) -> bool {
    now < deadline
}

/// Apakah proses ini sedang/baru saja menyuntik lewat `Sink` (lihat `OWN_INJECTION_UNTIL`).
pub(crate) fn own_injection_active() -> bool {
    injection_active(OWN_INJECTION_UNTIL.load(Ordering::SeqCst), now_ms())
}

pub struct Sink {
    connection: RustConnection,
    root: u32,
    keys: BTreeMap<[u8; 4], u8>,
    held: BTreeMap<Control, u8>,
    scroll_release: Option<u8>,
    scroll: ScrollAccum,
    monitors: Vec<MonitorInfo>,
    unsupported: u64,
}

fn x11_error(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("X11 input: {error}"))
}

fn refuse(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.to_string())
}

fn invalid(message: &str) -> io::Error {
    io::Error::other(format!("X11 input: {message}"))
}

impl Sink {
    /// Panggil setelah mendapat otorisasi lokal eksplisit untuk sesi ini.
    pub fn arm() -> io::Result<Sink> {
        if crate::detect_backend_from_env() != crate::Backend::X11 {
            return Err(refuse("X11 input requires a native X11 session"));
        }
        let display = env::var("DISPLAY").map_err(|_| refuse("Missing local X11 display"))?;
        let display = local_display(&display)
            .ok_or_else(|| refuse("X11 input requires a local Unix display"))?;
        let (connection, screen) = x11rb::connect(Some(&display)).map_err(x11_error)?;
        let root = connection.setup().roots[screen].root;
        let xwayland = connection
            .query_extension(b"XWAYLAND")
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        if xwayland.present {
            return Err(refuse("XWayland cannot provide native X11 input"));
        }
        connection
            .xinput_xi_query_version(2, 0)
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        let devices = connection
            .xinput_xi_query_device(Device::ALL)
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        if devices
            .infos
            .iter()
            .any(|device| device.name.starts_with(b"xwayland-"))
        {
            return Err(refuse("XWayland cannot provide native X11 input"));
        }
        let version = connection
            .xtest_get_version(2, 2)
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        if (version.major_version, version.minor_version) < (2, 2) {
            return Err(refuse("X11 input requires XTEST 2.2 or newer"));
        }
        let xkb = connection
            .xkb_use_extension(1, 0)
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        if !xkb.supported {
            return Err(refuse("X11 input requires XKB physical key names"));
        }
        let names = connection
            .xkb_get_names(ID::USE_CORE_KBD.into(), NameDetail::KEY_NAMES)
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        let setup = connection.setup();
        let mut keys = BTreeMap::new();
        for (index, key) in names
            .value_list
            .key_names
            .ok_or_else(|| invalid("Missing XKB physical key names"))?
            .into_iter()
            .enumerate()
        {
            let code = u8::try_from(usize::from(names.first_key) + index)
                .ok()
                .filter(|code| (setup.min_keycode..=setup.max_keycode).contains(code))
                .ok_or_else(|| invalid("Invalid XKB keycode"))?;
            if key.name != [0; 4] && keys.insert(key.name, code).is_some() {
                return Err(invalid("Ambiguous XKB physical key name"));
            }
        }
        if !keys.contains_key(b"AC01") {
            return Err(refuse("Unsupported XKB physical keyboard mapping"));
        }
        Ok(Sink {
            connection,
            root,
            keys,
            held: BTreeMap::new(),
            scroll_release: None,
            scroll: ScrollAccum::new(),
            monitors: Vec::new(),
            unsupported: 0,
        })
    }

    /// Daftar monitor terakhir dari `set_monitors` (dipakai `MoveTo` absolut oleh WS-71).
    pub fn monitors(&self) -> &[MonitorInfo] {
        &self.monitors
    }

    fn release_scroll(&mut self) -> io::Result<()> {
        if let Some(code) = self.scroll_release {
            self.event(BUTTON_RELEASE_EVENT, code, 0, 0)?;
            self.scroll_release = None;
        }
        Ok(())
    }

    fn pointer_button(&self, logical: u8) -> io::Result<Option<u8>> {
        let reply = self
            .connection
            .get_pointer_mapping()
            .map_err(x11_error)?
            .reply()
            .map_err(x11_error)?;
        Ok(reply
            .map
            .iter()
            .position(|&mapped| mapped == logical)
            .and_then(|index| u8::try_from(index + 1).ok()))
    }

    /// Permintaan bertanda `check` memastikan server X menerima event.
    fn event(&self, kind: u8, detail: u8, dx: i16, dy: i16) -> io::Result<()> {
        event_on(&self.connection, kind, detail, dx, dy)
    }

    /// `MotionNotify` absolut (detail 0) pada jendela root.
    fn move_to(&self, x: i16, y: i16) -> io::Result<()> {
        self.connection
            .xtest_fake_input(
                MOTION_NOTIFY_EVENT,
                0,
                x11rb::CURRENT_TIME,
                self.root,
                x,
                y,
                0,
            )
            .map_err(x11_error)?
            .check()
            .map_err(x11_error)
    }

    /// Melepas semua tuts/tombol tertahan lewat `held::release_all` (jalur tunggal K71-01).
    fn release_held(&mut self) -> io::Result<()> {
        let connection = &self.connection;
        release_all(&mut self.held, |control, code| {
            event_on(connection, control_event(control, false), code, 0, 0)
        })
    }

    /// Perbarui penanda (lihat `OWN_INJECTION_UNTIL`).
    fn mark(&self) {
        OWN_INJECTION_UNTIL.store(injection_deadline(now_ms()), Ordering::SeqCst);
    }

    /// Kode X untuk kontrol, atau `None` bila tak terpetakan.
    fn code_for(&self, control: Control) -> io::Result<Option<u8>> {
        match control {
            Control::Key(key) => Ok(key_name(key).and_then(|name| self.keys.get(name).copied())),
            Control::Button(button) => match logical_button(button) {
                Some(button) => self.pointer_button(button),
                None => Ok(None),
            },
        }
    }
}

/// `MoveTo` -> piksel root, atau `None` bila indeks monitor tak dikenal / monitor berukuran 0.
/// Hasil dijepit ke dalam monitor (denormalize <= w-1) dan ke rentang XTEST (`0..=i16::MAX`).
pub(crate) fn move_target(
    monitors: &[MonitorInfo],
    monitor: u16,
    x: u16,
    y: u16,
) -> Option<(i16, i16)> {
    let m = monitors.get(usize::from(monitor))?;
    if m.w == 0 || m.h == 0 {
        return None;
    }
    let scale = i64::from(if m.scale_milli == 0 {
        1000
    } else {
        m.scale_milli
    });
    let pixel = |origin: i32, norm: u16, span: u32| {
        let logical = i64::from(origin) + i64::from(denormalize(norm, span));
        ((logical * scale + 500).div_euclid(1000)).clamp(0, i64::from(i16::MAX)) as i16
    };
    Some((pixel(m.x, x, m.w), pixel(m.y, y, m.h)))
}

fn event_on(connection: &RustConnection, kind: u8, detail: u8, dx: i16, dy: i16) -> io::Result<()> {
    connection
        .xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, x11rb::NONE, dx, dy, 0)
        .map_err(x11_error)?
        .check()
        .map_err(x11_error)
}

fn control_event(control: Control, pressed: bool) -> u8 {
    match (control, pressed) {
        (Control::Key(_), true) => KEY_PRESS_EVENT,
        (Control::Key(_), false) => KEY_RELEASE_EVENT,
        (Control::Button(_), true) => BUTTON_PRESS_EVENT,
        (Control::Button(_), false) => BUTTON_RELEASE_EVENT,
    }
}

impl Sink {
    fn dispatch_inner(&mut self, input: Input) -> io::Result<()> {
        match input {
            Input::Down(control) if !self.held.contains_key(&control) => {
                let Some(code) = self.code_for(control)? else {
                    self.unsupported += 1;
                    return Ok(());
                };
                self.event(control_event(control, true), code, 0, 0)?;
                self.held.insert(control, code);
            }
            Input::Up(control) => {
                if let Some(&code) = self.held.get(&control) {
                    self.event(control_event(control, false), code, 0, 0)?;
                    self.held.remove(&control);
                }
            }
            Input::Motion { dx, dy } => {
                self.event(MOTION_NOTIFY_EVENT, 1, motion_delta(dx), motion_delta(dy))?;
            }
            Input::Scroll { dx, dy } => {
                self.release_scroll()?;
                for (button, steps) in self.scroll.push(dx, dy) {
                    if steps == 0 {
                        continue;
                    }
                    let Some(code) = self.pointer_button(button)? else {
                        self.unsupported += 1;
                        continue;
                    };
                    for _ in 0..steps {
                        self.event(BUTTON_PRESS_EVENT, code, 0, 0)?;
                        self.scroll_release = Some(code);
                        self.release_scroll()?;
                    }
                }
            }
            Input::MoveTo { monitor, x, y } => match move_target(&self.monitors, monitor, x, y) {
                Some((px, py)) => self.move_to(px, py)?,
                None => self.unsupported += 1, // T-2
            },
            Input::Down(_) => {}
        }
        Ok(())
    }
}

impl InputSink for Sink {
    fn caps(&self) -> SinkCaps {
        SinkCaps {
            pointer_absolute: true, // XTEST >= 2.2 verifikasi di `arm`
            keyboard: true,
            buttons: true,
            scroll: true,
        }
    }

    fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
        self.monitors = monitors.to_vec();
    }

    fn dispatch(&mut self, input: Input) -> io::Result<()> {
        // Aktif SEBELUM event keluar (capture bisa menerimanya sebelum kita kembali), lalu
        // dihitung ulang dari keadaan akhir.
        self.mark();
        let result = self.dispatch_inner(input);
        self.mark();
        result
    }

    fn unsupported_count(&self) -> u64 {
        self.unsupported
    }

    fn cleanup_pending(&self) -> bool {
        cleanup_pending(self.scroll_release, &self.held)
    }

    /// Melepas semua tuts/tombol tertahan (yang gagal tetap tercatat; galat pertama dikembalikan
    /// setelah semua dicoba), lalu pelepasan roda tertunda, dan membuang sisa akumulator scroll.
    fn finish_cleanup(&mut self) -> io::Result<()> {
        self.scroll.reset();
        if !self.cleanup_pending() {
            // Nothing to inject. Keep the first local input after a handoff.
            return Ok(());
        }
        self.mark();
        let held_result = self.release_held();
        let scroll_result = self.release_scroll();
        self.mark();
        held_result.and(scroll_result)
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        // Upaya terbaik: jangan tinggalkan tuts/tombol tertahan di server X.
        self.mark();
        let _ = self.release_held();
        let _ = self.release_scroll();
        self.mark();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn mon(id: &str, x: i32, y: i32, w: u32, h: u32, scale_milli: u32) -> MonitorInfo {
        MonitorInfo {
            id: id.into(),
            x,
            y,
            w,
            h,
            scale_milli,
            primary: x == 0,
        }
    }

    #[test]
    fn injection_marker_window() {
        // Aktif tepat sampai now + ekor; sebelum injeksi apa pun (0) tidak aktif.
        let d = injection_deadline(1000);
        assert_eq!(d, 1200);
        assert!(injection_active(d, 1000) && injection_active(d, 1199));
        assert!(!injection_active(d, 1200) && !injection_active(d, 5000));
        assert!(!injection_active(0, 0));
        // Tidak meluap.
        assert_eq!(injection_deadline(u64::MAX), u64::MAX);
    }

    #[test]
    fn move_target_denormalizes_per_monitor() {
        let ms = [
            mon("A", 0, 0, 960, 1080, 1000),
            mon("B", 960, 0, 960, 1080, 1000),
        ];
        let t = |m, x, y| move_target(&ms, m, x, y).unwrap();
        assert_eq!(t(0, 0, 0), (0, 0));
        assert_eq!(t(0, 65535, 65535), (959, 1079)); // piksel terakhir, bukan lebar
        assert_eq!(t(1, 0, 0), (960, 0));
        assert_eq!(t(1, 65535, 65535), (1919, 1079));
    }

    #[test]
    fn move_target_scale_and_unknown() {
        // Skala 2x: ruang logis 100x100 = 200x200 piksel; titik terakhir logis 99 -> piksel 198.
        let ms = [mon("A", 10, 20, 100, 100, 2000), mon("Z", 0, 0, 0, 5, 1000)];
        assert_eq!(move_target(&ms, 0, 0, 0), Some((20, 40)));
        assert_eq!(move_target(&ms, 0, 65535, 65535), Some((218, 238)));
        assert_eq!(move_target(&ms, 1, 0, 0), None); // ukuran 0
        assert_eq!(move_target(&ms, 2, 0, 0), None); // indeks di luar daftar
        assert_eq!(move_target(&[], 0, 0, 0), None);
        // Skala 0 dianggap 1000; hasil dijepit ke rentang XTEST.
        assert_eq!(
            move_target(&[mon("A", 5, 5, 10, 10, 0)], 0, 0, 0),
            Some((5, 5))
        );
        let huge = [mon("H", 40_000, -9, 10, 10, 1000)];
        assert_eq!(move_target(&huge, 0, 0, 0), Some((i16::MAX, 0)));
    }
}

/// Tes yang butuh server X (`platform/linux/tests/xvfb/jalankan.sh`). Gagal (bukan lewat diam-diam)
/// bila `DISPLAY` tidak ada. Tiap tes membersihkan keadaan server.
#[cfg(test)]
mod xvfb {
    use super::tests::mon;
    use super::*;
    use crate::x11::repeat;
    use std::thread::sleep;
    use std::time::{Duration, Instant};
    use x11rb::protocol::xproto::{CreateWindowAux, EventMask, InputFocus, WindowClass};
    use x11rb::protocol::Event;
    use x11rb::wrapper::ConnectionExt as _;
    use x11rb::COPY_DEPTH_FROM_PARENT;

    struct Observer {
        c: RustConnection,
        root: u32,
        size: (u16, u16),
    }

    fn observer() -> Observer {
        // Xvfb tanpa -noreset mereset diri saat klien terakhir putus; ulangi sebentar saat itu.
        let mut last = None;
        let (c, n) = (0..50)
            .find_map(|_| match x11rb::connect(None) {
                Ok(ok) => Some(ok),
                Err(e) => {
                    last = Some(e);
                    sleep(Duration::from_millis(100));
                    None
                }
            })
            .unwrap_or_else(|| {
                panic!("butuh server X: DISPLAY is unset / tak terjangkau: {last:?}")
            });
        let s = &c.setup().roots[n];
        let (root, size) = (s.root, (s.width_in_pixels, s.height_in_pixels));
        Observer { c, root, size }
    }

    fn armed() -> Sink {
        if env::var_os("XDG_SESSION_TYPE").is_none() {
            env::set_var("XDG_SESSION_TYPE", "x11");
        }
        Sink::arm().expect("Sink::arm gagal (butuh server X: DISPLAY, XTEST, XKB)")
    }

    fn eventually(mut f: impl FnMut() -> bool) -> bool {
        for _ in 0..100 {
            if f() {
                return true;
            }
            sleep(Duration::from_millis(20));
        }
        false
    }

    impl Observer {
        fn pointer(&self) -> (i16, i16, u16) {
            let r = self.c.query_pointer(self.root).unwrap().reply().unwrap();
            (r.root_x, r.root_y, u16::from(r.mask))
        }

        fn key_down(&self, code: u8) -> bool {
            let r = self.c.query_keymap().unwrap().reply().unwrap();
            r.keys[usize::from(code / 8)] & (1 << (code % 8)) != 0
        }

        /// Jendela 300x300 di (0,0) dengan fokus keyboard, memilih `mask`.
        fn window(&self, mask: EventMask) -> u32 {
            let win = self.c.generate_id().unwrap();
            self.c
                .create_window(
                    COPY_DEPTH_FROM_PARENT,
                    win,
                    self.root,
                    0,
                    0,
                    300,
                    300,
                    0,
                    WindowClass::INPUT_OUTPUT,
                    0,
                    &CreateWindowAux::new().event_mask(mask),
                )
                .unwrap();
            self.c.map_window(win).unwrap();
            self.c
                .set_input_focus(InputFocus::POINTER_ROOT, win, x11rb::CURRENT_TIME)
                .unwrap();
            self.c.sync().unwrap();
            win
        }

        fn drain(&self) -> Vec<Event> {
            self.c.sync().unwrap();
            let mut out = Vec::new();
            while let Some(e) = self.c.poll_for_event().unwrap() {
                out.push(e);
            }
            out
        }
    }

    fn full(o: &Observer) -> [MonitorInfo; 1] {
        [mon(
            "X",
            0,
            0,
            u32::from(o.size.0),
            u32::from(o.size.1),
            1000,
        )]
    }

    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_inject_moveto_corners_and_center() {
        let o = observer();
        let mut s = armed();
        assert!(s.caps().pointer_absolute);
        s.set_monitors(&full(&o));
        let (w, h) = (
            i16::try_from(o.size.0).unwrap(),
            i16::try_from(o.size.1).unwrap(),
        );
        let cases = [
            (0, 0, (0, 0)),
            (65535, 0, (w - 1, 0)),
            (0, 65535, (0, h - 1)),
            (65535, 65535, (w - 1, h - 1)),
            (
                32768,
                32768,
                (
                    i16::try_from(denormalize(32768, u32::from(o.size.0))).unwrap(),
                    i16::try_from(denormalize(32768, u32::from(o.size.1))).unwrap(),
                ),
            ),
        ];
        for (x, y, want) in cases {
            s.dispatch(Input::MoveTo { monitor: 0, x, y }).unwrap();
            assert!(
                eventually(|| (o.pointer().0, o.pointer().1) == want),
                "({x},{y}) -> {want:?}, dapat {:?}",
                o.pointer()
            );
        }
        // Monitor kedua (separuh kanan) memakai asal globalnya sendiri.
        let half = u32::from(o.size.0) / 2;
        s.set_monitors(&[
            mon("A", 0, 0, half, u32::from(o.size.1), 1000),
            mon("B", half as i32, 0, half, u32::from(o.size.1), 1000),
        ]);
        s.dispatch(Input::MoveTo {
            monitor: 1,
            x: 0,
            y: 0,
        })
        .unwrap();
        assert!(eventually(
            || (o.pointer().0, o.pointer().1) == (half as i16, 0)
        ));
        assert_eq!(s.unsupported_count(), 0);
    }

    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_inject_moveto_unknown_monitor_is_counted_not_moved() {
        let o = observer();
        let mut s = armed();
        s.set_monitors(&full(&o));
        s.dispatch(Input::MoveTo {
            monitor: 0,
            x: 0,
            y: 0,
        })
        .unwrap();
        assert!(eventually(|| (o.pointer().0, o.pointer().1) == (0, 0)));
        s.dispatch(Input::MoveTo {
            monitor: 7,
            x: 65535,
            y: 65535,
        })
        .unwrap();
        s.set_monitors(&[]);
        s.dispatch(Input::MoveTo {
            monitor: 0,
            x: 65535,
            y: 65535,
        })
        .unwrap();
        assert_eq!(s.unsupported_count(), 2);
        assert_eq!((o.pointer().0, o.pointer().1), (0, 0));
    }

    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_inject_key_and_button_down_up() {
        let o = observer();
        let mut s = armed();
        let a = s.keys[b"AC01"];
        let key = Control::Key(0x04);
        s.dispatch(Input::Down(key)).unwrap();
        s.dispatch(Input::Down(key)).unwrap(); // ganda diabaikan
        assert!(eventually(|| o.key_down(a)));
        assert!(s.cleanup_pending());
        s.dispatch(Input::Up(key)).unwrap();
        assert!(eventually(|| !o.key_down(a)));
        s.dispatch(Input::Down(Control::Button(1))).unwrap();
        assert!(eventually(|| o.pointer().2 & 0x100 != 0)); // Button1Mask
        s.dispatch(Input::Up(Control::Button(1))).unwrap();
        assert!(eventually(|| o.pointer().2 & 0x100 == 0));
        // Kanan (K-1 tombol 2) = tombol X 3; tengah (K-1 tombol 3) = tombol X 2; tuts tak terpetakan -> Ok + hitung.
        s.dispatch(Input::Down(Control::Button(2))).unwrap();
        assert!(eventually(|| o.pointer().2 & 0x400 != 0)); // Button3Mask
        s.dispatch(Input::Up(Control::Button(2))).unwrap();
        s.dispatch(Input::Down(Control::Button(3))).unwrap();
        assert!(eventually(|| o.pointer().2 & 0x200 != 0)); // Button2Mask
        s.dispatch(Input::Up(Control::Button(3))).unwrap();
        s.dispatch(Input::Down(Control::Key(0xfff0))).unwrap();
        assert_eq!(s.unsupported_count(), 1);
        assert!(!s.cleanup_pending());
    }

    #[test]
    #[ignore = "requires a private Xvfb with the evdev keycode set"]
    fn xvfb_inject_extended_layout_buttons_and_cleanup() {
        let o = observer();
        let mut s = armed();
        let win = o.window(EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE);
        s.set_monitors(&full(&o));
        s.dispatch(Input::MoveTo {
            monitor: 0,
            x: 0,
            y: 0,
        })
        .unwrap();
        for (usage, code) in [
            (0x68, 191),
            (0x73, 202),
            (0x48, 127),
            (0x65, 135),
            (0x85, 129),
            (0x87, 97),
            (0x89, 132),
            (0x8c, 103),
            (0x90, 130),
        ] {
            let key = Control::Key(usage);
            s.dispatch(Input::Down(key)).unwrap();
            assert!(eventually(|| o.key_down(code)), "usage {usage:x}");
            s.dispatch(Input::Up(key)).unwrap();
            assert!(eventually(|| !o.key_down(code)));
        }
        o.drain();
        for (logical, code) in [(4, 8), (5, 9)] {
            s.dispatch(Input::Down(Control::Button(logical))).unwrap();
            assert!(s.cleanup_pending());
            s.finish_cleanup().unwrap();
            let mut got = Vec::new();
            assert!(eventually(|| {
                got.extend(o.drain().into_iter().filter_map(|e| match e {
                    Event::ButtonPress(b) if b.event == win => Some((b.detail, true)),
                    Event::ButtonRelease(b) if b.event == win => Some((b.detail, false)),
                    _ => None,
                }));
                got.len() >= 2
            }));
            assert_eq!(got, [(code, true), (code, false)]);
        }
        assert_eq!(s.unsupported_count(), 0);
        assert!(!s.cleanup_pending());
        o.c.destroy_window(win).unwrap();
        o.c.sync().unwrap();
    }

    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_inject_scroll_buttons() {
        let o = observer();
        let mut s = armed();
        s.set_monitors(&full(&o));
        let win = o.window(EventMask::BUTTON_PRESS);
        s.dispatch(Input::MoveTo {
            monitor: 0,
            x: 0,
            y: 0,
        })
        .unwrap();
        assert!(eventually(|| (o.pointer().0, o.pointer().1) == (0, 0)));
        o.drain();
        for (dx, dy, button) in [(0, 120, 4u8), (0, -120, 5), (120, 0, 6), (-120, 0, 7)] {
            s.dispatch(Input::Scroll { dx, dy }).unwrap();
            let mut got = Vec::new();
            eventually(|| {
                got.extend(o.drain().into_iter().filter_map(|e| match e {
                    Event::ButtonPress(b) if b.event == win => Some(b.detail),
                    _ => None,
                }));
                !got.is_empty()
            });
            assert_eq!(got, [button], "scroll ({dx},{dy})");
        }
        // Sisa < 1 takik tidak mengirim apa pun.
        s.dispatch(Input::Scroll { dx: 0, dy: 60 }).unwrap();
        assert!(o.drain().is_empty());
        assert_eq!(s.unsupported_count(), 0);
        assert!(!s.cleanup_pending());
        s.finish_cleanup().unwrap();
        assert_eq!(s.scroll.remainder(), (0, 0));
        s.dispatch(Input::Scroll { dx: 0, dy: 60 }).unwrap();
        o.c.sync().unwrap();
        assert!(o.drain().is_empty(), "old lease's half step was replayed");
        assert_eq!(s.scroll.remainder(), (0, 60));
        o.c.destroy_window(win).unwrap();
        o.c.sync().unwrap();
    }

    /// K71-01: pelepasan lewat `held::release_all` pada `Drop` dan `finish_cleanup`. Gagal bila
    /// jalur itu tidak memanggil `held` (diverifikasi dengan mutasi sementara, lihat rincian).
    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_inject_held_released_on_drop_and_cleanup() {
        let o = observer();
        let mut s = armed();
        let (ca, cb) = (s.keys[b"AC01"], s.keys[b"AB05"]);
        // Lewat finish_cleanup.
        s.dispatch(Input::Down(Control::Key(0x04))).unwrap();
        s.dispatch(Input::Down(Control::Button(1))).unwrap();
        assert!(eventually(|| o.key_down(ca) && o.pointer().2 & 0x100 != 0));
        assert!(s.cleanup_pending());
        s.finish_cleanup().unwrap();
        assert!(!s.cleanup_pending());
        assert!(
            eventually(|| !o.key_down(ca) && o.pointer().2 & 0x100 == 0),
            "finish_cleanup tidak melepas"
        );
        // Lewat Drop.
        s.dispatch(Input::Down(Control::Key(0x04))).unwrap();
        s.dispatch(Input::Down(Control::Key(0x05))).unwrap();
        s.dispatch(Input::Down(Control::Button(1))).unwrap();
        s.dispatch(Input::Down(Control::Button(3))).unwrap();
        assert!(eventually(|| o.key_down(ca)
            && o.key_down(cb)
            && o.pointer().2 & 0x300 == 0x300));
        drop(s);
        assert!(
            eventually(|| !o.key_down(ca) && !o.key_down(cb) && o.pointer().2 & 0x300 == 0),
            "Drop meninggalkan tuts/tombol tertahan di server X"
        );
    }

    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_inject_xkb_repeat_timing_readable() {
        let _o = observer(); // menahan server agar tidak reset
        let t = repeat::system_timing().expect("XKB GetControls");
        eprintln!("R2 xkb timing: {t:?}");
        assert!(t.delay > Duration::ZERO && t.interval > Duration::ZERO);
        assert!(t.delay >= t.interval);
    }

    /// R2: server X mengulang tuts yang ditahan lewat XTEST (tanpa detectable autorepeat
    /// tiap pengulangan = pasangan KeyRelease+KeyPress). Tahan 1,5 detik pada jendela berfokus.
    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_inject_r2_server_repeats_held_key() {
        let o = observer();
        let mut s = armed();
        let timing = repeat::system_timing().unwrap();
        let win = o.window(EventMask::KEY_PRESS | EventMask::KEY_RELEASE);
        o.drain();
        s.dispatch(Input::Down(Control::Key(0x04))).unwrap();
        let start = Instant::now();
        sleep(Duration::from_millis(1500));
        s.dispatch(Input::Up(Control::Key(0x04))).unwrap();
        let (mut presses, mut releases) = (0u32, 0u32);
        sleep(Duration::from_millis(100));
        for e in o.drain() {
            match e {
                Event::KeyPress(k) if k.event == win => presses += 1,
                Event::KeyRelease(k) if k.event == win => releases += 1,
                _ => {}
            }
        }
        eprintln!(
            "R2 hasil: timing={timing:?} tahan={:?} KeyPress={presses} KeyRelease={releases}",
            start.elapsed()
        );
        o.c.destroy_window(win).unwrap();
        o.c.sync().unwrap();
        // Putusan R2: server X yang mengulang (>= 1 + (1500 - delay) / interval, dengan kelonggaran),
        // jadi `Sink` TIDAK memasang `Repeater` (pengulangan ganda).
        let expected =
            1 + (1500u128.saturating_sub(timing.delay.as_millis())) / timing.interval.as_millis();
        assert!(
            presses >= 5 && u128::from(presses) * 10 >= expected * 7,
            "server tidak mengulang: {presses} KeyPress"
        );
        assert!(
            u128::from(presses) <= expected + 2,
            "pengulangan ganda: {presses} KeyPress"
        );
        assert_eq!(releases, presses, "Up terakhir tepat satu");
    }
}
