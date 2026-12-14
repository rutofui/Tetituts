//! Adaptor X11 (XTEST/XInput/XKB/RandR/XFixes lewat x11rb `RustConnection`, Rust murni).
//!
//! Submodul MURNI (`keymap`, `scroll`, `repeat`, `held`) serta `capture`, `clipboard`, `monitors`
//! (bagian murninya) tidak digerbangi `cfg` agar dites di host mana pun; pemakaian x11rb di dalam
//! `capture.rs`, `clipboard.rs`, `monitors.rs` WAJIB `#[cfg(target_os = "linux")]` di berkas itu.
//! Adaptor ber-API X11 lain (`inject`, `permissions`, `cursor`, `drag`) hanya dikompilasi di Linux.
//!
//! KONSTRUKTOR BEKU: `x11::available() -> bool`,
//! `x11::adapters(opts: &AdapterOpts) -> io::Result<Adapters>`  (hanya Linux).

pub mod capture;
// `clipboard` dan `monitors` punya bagian murni (daftar URI, penyusunan monitor) yang dites di host;
// pemakaian x11rb di dalamnya WAJIB `#[cfg(target_os = "linux")]` di berkas itu.
pub mod clipboard;
pub mod held;
pub mod keymap;
pub mod monitors;
pub mod repeat;
pub mod scroll;

#[cfg(target_os = "linux")]
pub mod cursor;
#[cfg(target_os = "linux")]
pub mod drag;
#[cfg(target_os = "linux")]
pub mod inject;
#[cfg(target_os = "linux")]
pub mod permissions;

#[cfg(all(test, target_os = "linux"))]
fn xvfb_pid() -> u32 {
    // Multiple Xvfb jobs may run concurrently. Only pause the
    // server for this test's local display, never an unrelated one.
    let display = std::env::var("DISPLAY").expect("missing DISPLAY");
    let number: u32 = display
        .strip_prefix(':')
        .expect("expected local Xvfb")
        .split('.')
        .next()
        .unwrap()
        .parse()
        .expect("invalid display");
    let pid: u32 = std::fs::read_to_string(format!("/tmp/.X{number}-lock"))
        .expect("missing Xvfb lock")
        .trim()
        .parse()
        .expect("invalid Xvfb PID");
    assert!(pid > 1);
    assert_eq!(
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .unwrap()
            .trim(),
        "Xvfb"
    );
    let args = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap();
    let expected = format!(":{number}");
    assert!(args
        .split(|b| *b == 0)
        .any(|arg| arg == expected.as_bytes()));
    pid
}

/// Sesi X11 asli tersedia (hanya Linux): jenis sesi X11 dan `DISPLAY` terisi.
pub fn available() -> bool {
    cfg!(target_os = "linux")
        && crate::detect_backend_from_env() == crate::Backend::X11
        && std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty())
}

/// Menerjemahkan `DISPLAY` ke alamat soket Unix eksplisit; selain display lokal -> `None`
/// (penolakan display non-lokal, salinan `x11_input.rs`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn local_display(display: &str) -> Option<String> {
    let number = display
        .strip_prefix(":")
        .or_else(|| display.strip_prefix("unix:"))
        .or_else(|| display.strip_prefix("unix/:"))?;
    let valid_number =
        |part: &str| part.bytes().all(|byte| byte.is_ascii_digit()) && part.parse::<u16>().is_ok();
    match number.split_once('.') {
        Some((display, screen)) if valid_number(display) && valid_number(screen) => {}
        None if valid_number(number) => {}
        _ => return None,
    }
    // Transport Unix eksplisit mematikan fallback TCP localhost x11rb.
    Some(format!("unix/:{number}"))
}

/// Delta gerak relatif dijepit ke `i16` (rentang XTEST).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn motion_delta(delta: i32) -> i16 {
    delta.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

/// Merakit adaptor X11; komponen yang gagal dibuat diganti komponen nol. Selalu `Ok` (kerangka).
#[cfg(target_os = "linux")]
pub fn adapters(opts: &crate::AdapterOpts) -> std::io::Result<tetituts::ports::Adapters> {
    let mut set = crate::fallback();
    if let Ok(sink) = inject::Sink::arm() {
        set.sink = Box::new(sink);
    }
    if let Ok(source) = capture::Source::new() {
        set.source = Box::new(source);
    }
    if let Ok(monitors) = monitors::Provider::new() {
        set.monitors = Box::new(monitors);
    }
    if let Ok(clipboard) = clipboard::System::new(opts) {
        set.clipboard = Box::new(clipboard);
    }
    if let Ok(permissions) = permissions::Os::new() {
        set.permissions = Box::new(permissions);
    }
    Ok(set)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_only_local_displays() {
        assert_eq!(local_display(":0.1").as_deref(), Some("unix/:0.1"));
        assert_eq!(local_display("unix/:12").as_deref(), Some("unix/:12"));
        assert_eq!(local_display("unix:3").as_deref(), Some("unix/:3"));
        for display in [
            "localhost:10.0",
            "host:0",
            "tcp/:0",
            ":0.1.2",
            ":",
            ":99999",
            "",
        ] {
            assert_eq!(local_display(display), None, "{display}");
        }
    }

    #[test]
    fn motion_delta_clamps() {
        assert_eq!(motion_delta(i32::MIN), i16::MIN);
        assert_eq!(motion_delta(i32::MAX), i16::MAX);
        assert_eq!(motion_delta(-5), -5);
    }

    #[test]
    fn available_is_false_off_linux() {
        if !cfg!(target_os = "linux") {
            assert!(!super::available());
        }
    }
}
