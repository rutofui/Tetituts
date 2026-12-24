//! Daftar monitor x11 lewat RandR (`MonitorProvider`).
//!
//! KONSTRUKTOR BEKU: `x11::monitors::Provider::new() -> io::Result<Provider>`  (impl `MonitorProvider`)
//!
//! `monitors()`: RandR >= 1.5 `GetMonitors(active)`; `id` = nama monitor (atom; untuk monitor otomatis
//! sama dengan nama keluaran, mis. "HDMI-1"). RandR lebih lama: keluaran terhubung dengan CRTC aktif.
//! Tanpa RandR: satu monitor sebesar layar akar ("X11"). Koordinat = piksel X (X11 tidak punya skala
//! logis, `scale_milli` = 1000). Penyusunan/urutan resmi (provider satu-satunya sumber urutan)
//! ada di [`arrange`] (murni, dites di host): klon (geometri sama) digabung, utama dulu, lalu `(x, y, id)`.
//!
//! `watch`: thread latar dengan koneksi sendiri memilih `ScreenChange/CrtcChange/OutputChange`; setelah
//! pemicu menunggu tenang [`DEBOUNCE`], lalu mengirim `()` hanya bila daftar benar-benar berubah.
//! Thread berhenti saat `send` gagal atau koneksi putus.

use std::io;
use std::sync::mpsc::Sender;
use tetituts::ports::MonitorProvider;
use tetituts::proto::MonitorInfo;
#[cfg(test)]
use tetituts::proto::MAX_MONITOR_ID_BYTES;

/// Monitor mentah dari RandR sebelum disusun.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawMonitor {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub primary: bool,
}

/// Merge mirrored rectangles, preferring the primary and then the first
/// name. Distinct rectangles must survive even if RandR supplies a blank
/// name or two names that share their first 64 bytes.
pub fn arrange(raw: Vec<RawMonitor>) -> Vec<MonitorInfo> {
    let mut raw: Vec<RawMonitor> = raw.into_iter().filter(|m| m.w > 0 && m.h > 0).collect();
    raw.sort_by(|a, b| b.primary.cmp(&a.primary).then_with(|| a.name.cmp(&b.name)));
    let mut out = Vec::new();
    let mut rectangles = std::collections::HashSet::new();
    for m in raw {
        if !rectangles.insert((m.x, m.y, m.w, m.h)) {
            continue;
        }
        let id = if m.name.trim().is_empty() {
            format!("X11@{},{}", m.x, m.y)
        } else {
            crate::monitor_ids::bounded(&m.name)
        };
        out.push(MonitorInfo {
            id,
            x: m.x,
            y: m.y,
            w: m.w,
            h: m.h,
            scale_milli: 1000,
            primary: m.primary,
        });
    }
    crate::monitor_ids::distinguish(&mut out);
    let key = |m: &MonitorInfo| (m.x, m.y, m.id.clone());
    match out.iter().position(|m| m.primary) {
        // `out` sudah menaruh yang utama lebih dulu; jadikan satu-satunya.
        Some(first) => out
            .iter_mut()
            .enumerate()
            .for_each(|(i, m)| m.primary = i == first),
        None => {
            if let Some(i) = (0..out.len()).min_by_key(|&i| key(&out[i])) {
                out[i].primary = true;
            }
        }
    }
    out.sort_by(|a, b| b.primary.cmp(&a.primary).then_with(|| key(a).cmp(&key(b))));
    out
}

#[cfg(target_os = "linux")]
mod rr {
    use super::{arrange, RawMonitor};
    use std::io;
    use tetituts::proto::MonitorInfo;
    use x11rb::connection::Connection;
    use x11rb::protocol::randr::{self, ConnectionExt as _};
    use x11rb::protocol::xproto::{ConnectionExt as _, Window};
    use x11rb::rust_connection::RustConnection;

    pub fn err(e: impl std::fmt::Display) -> io::Error {
        io::Error::other(format!("X11 monitors: {e}"))
    }

    pub fn connect() -> io::Result<(RustConnection, Window, String)> {
        let display = std::env::var("DISPLAY").map_err(|_| err("DISPLAY is unset"))?;
        let display = crate::x11::local_display(&display)
            .ok_or_else(|| err("Only local Unix displays are supported"))?;
        let (conn, screen) = x11rb::connect(Some(&display)).map_err(err)?;
        let root = conn.setup().roots[screen].root;
        Ok((conn, root, display))
    }

    pub fn snapshot(conn: &RustConnection, root: Window) -> io::Result<Vec<MonitorInfo>> {
        let version = conn
            .randr_query_version(1, 5)
            .ok()
            .and_then(|c| c.reply().ok());
        let raw = match version {
            Some(v) if (v.major_version, v.minor_version) >= (1, 5) => monitors_15(conn, root)?,
            Some(_) => outputs(conn, root)?,
            None => {
                let g = conn.get_geometry(root).map_err(err)?.reply().map_err(err)?;
                vec![RawMonitor {
                    name: "X11".into(),
                    x: 0,
                    y: 0,
                    w: g.width.into(),
                    h: g.height.into(),
                    primary: true,
                }]
            }
        };
        Ok(arrange(raw))
    }

    fn monitors_15(conn: &RustConnection, root: Window) -> io::Result<Vec<RawMonitor>> {
        let reply = conn
            .randr_get_monitors(root, true)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let mut out = Vec::new();
        for m in reply.monitors {
            let name = conn
                .get_atom_name(m.name)
                .map_err(err)?
                .reply()
                .map_err(err)?;
            out.push(RawMonitor {
                name: String::from_utf8_lossy(&name.name).into_owned(),
                x: m.x.into(),
                y: m.y.into(),
                w: m.width.into(),
                h: m.height.into(),
                primary: m.primary,
            });
        }
        Ok(out)
    }

    fn outputs(conn: &RustConnection, root: Window) -> io::Result<Vec<RawMonitor>> {
        let res = conn
            .randr_get_screen_resources_current(root)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let primary = conn
            .randr_get_output_primary(root)
            .map_err(err)?
            .reply()
            .map_err(err)?
            .output;
        let mut out = Vec::new();
        for o in res.outputs {
            let info = conn
                .randr_get_output_info(o, res.config_timestamp)
                .map_err(err)?
                .reply()
                .map_err(err)?;
            if info.crtc == 0 {
                continue;
            }
            let crtc = conn
                .randr_get_crtc_info(info.crtc, res.config_timestamp)
                .map_err(err)?
                .reply()
                .map_err(err)?;
            if crtc.mode == 0 {
                continue;
            }
            out.push(RawMonitor {
                name: String::from_utf8_lossy(&info.name).into_owned(),
                x: crtc.x.into(),
                y: crtc.y.into(),
                w: crtc.width.into(),
                h: crtc.height.into(),
                primary: o == primary,
            });
        }
        Ok(out)
    }

    pub fn select(conn: &RustConnection, root: Window) -> io::Result<()> {
        let mask = randr::NotifyMask::SCREEN_CHANGE
            | randr::NotifyMask::CRTC_CHANGE
            | randr::NotifyMask::OUTPUT_CHANGE;
        conn.randr_select_input(root, mask)
            .map_err(err)?
            .check()
            .map_err(err)
    }
}

pub struct Provider {
    #[cfg(target_os = "linux")]
    conn: x11rb::rust_connection::RustConnection,
    #[cfg(target_os = "linux")]
    root: u32,
}

impl Provider {
    #[cfg(target_os = "linux")]
    pub fn new() -> io::Result<Provider> {
        let (conn, root, _) = rr::connect()?;
        Ok(Provider { conn, root })
    }

    /// Host non-Linux: tidak ada X11; pemanggil memakai komponen nol.
    #[cfg(not(target_os = "linux"))]
    pub fn new() -> io::Result<Provider> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "monitors: X11 hanya di Linux",
        ))
    }
}

#[cfg(target_os = "linux")]
impl MonitorProvider for Provider {
    fn monitors(&self) -> io::Result<Vec<MonitorInfo>> {
        rr::snapshot(&self.conn, self.root)
    }

    fn watch(&self, changed: Sender<()>) {
        use std::time::Duration;
        use x11rb::connection::Connection;
        use x11rb::protocol::Event;
        const DEBOUNCE: Duration = Duration::from_millis(250);
        let spawned = std::thread::Builder::new()
            .name("x11-monitors-watch".into())
            .spawn(move || {
                let Ok((conn, root, _)) = rr::connect() else {
                    return;
                };
                if rr::select(&conn, root).is_err() {
                    return;
                }
                let mut last = rr::snapshot(&conn, root).unwrap_or_default();
                loop {
                    match conn.wait_for_event() {
                        Ok(Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_)) => {}
                        Ok(_) => continue,
                        Err(_) => return,
                    }
                    std::thread::sleep(DEBOUNCE);
                    while let Ok(Some(_)) = conn.poll_for_event() {}
                    let Ok(now) = rr::snapshot(&conn, root) else {
                        continue;
                    };
                    if now != last {
                        last = now;
                        if changed.send(()).is_err() {
                            return;
                        }
                    }
                }
            });
        let _ = spawned; // gagal membuat utas: tanpa pemberitahuan (pemanggil tetap bisa memoll monitors()).
    }
}

#[cfg(not(target_os = "linux"))]
impl MonitorProvider for Provider {
    fn monitors(&self) -> io::Result<Vec<MonitorInfo>> {
        Ok(Vec::new())
    }

    fn watch(&self, _changed: Sender<()>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(name: &str, x: i32, y: i32, w: u32, h: u32, primary: bool) -> RawMonitor {
        RawMonitor {
            name: name.into(),
            x,
            y,
            w,
            h,
            primary,
        }
    }

    #[test]
    fn primary_first_then_x_y_id() {
        let out = arrange(vec![
            raw("DP-2", 3840, 0, 1920, 1080, false),
            raw("DP-1", 1920, 0, 1920, 1080, false),
            raw("HDMI-1", 0, 0, 1920, 1080, true),
            raw("DP-3", 1920, 1080, 1920, 1080, false),
        ]);
        let ids: Vec<_> = out.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["HDMI-1", "DP-1", "DP-3", "DP-2"]);
        assert_eq!(out.iter().filter(|m| m.primary).count(), 1);
        assert!(out[0].primary && out.iter().all(|m| m.scale_milli == 1000));
    }

    #[test]
    fn a_shared_long_prefix_does_not_merge_two_displays() {
        let prefix = "画面".repeat(12);
        let a = raw(&format!("{prefix}-A"), 0, 0, 10, 10, false);
        let b = raw(&format!("{prefix}-B"), 10, 0, 10, 10, true);
        let both = arrange(vec![a.clone(), b.clone()]);
        assert_eq!(both.len(), 2);
        assert_eq!(both, arrange(vec![b.clone(), a.clone()]));
        assert_ne!(both[0].id, both[1].id);
        for (monitor, source) in both.iter().zip([b, a]) {
            assert_eq!(monitor.id, arrange(vec![source])[0].id);
            assert!(monitor.id.len() <= MAX_MONITOR_ID_BYTES);
        }
    }

    #[test]
    fn unnamed_outputs_get_distinct_nonempty_ids() {
        let a = raw("  ", -10, 0, 10, 10, false);
        let b = raw("", 0, 0, 10, 10, true);
        let both = arrange(vec![a.clone(), b.clone()]);
        assert_eq!(both, arrange(vec![b, a]));
        assert_eq!(both[0].id, "X11@0,0");
        assert_eq!(both[1].id, "X11@-10,0");
    }

    #[test]
    fn order_is_input_independent() {
        let a = vec![
            raw("B", 0, 0, 10, 10, false),
            raw("A", 20, 0, 10, 10, false),
        ];
        let mut b = a.clone();
        b.reverse();
        assert_eq!(arrange(a), arrange(b));
    }

    #[test]
    fn clones_are_merged_primary_wins() {
        let out = arrange(vec![
            raw("A-1", 0, 0, 1920, 1080, false),
            raw("Z-1", 0, 0, 1920, 1080, true),
            raw("B-1", 1920, 0, 1280, 720, false),
        ]);
        let ids: Vec<_> = out.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["Z-1", "B-1"]);
    }

    #[test]
    fn no_primary_picks_top_left_and_extra_primaries_are_demoted() {
        let out = arrange(vec![
            raw("R", 1920, 0, 10, 10, false),
            raw("L", 0, 0, 10, 10, false),
        ]);
        assert_eq!(
            (out[0].id.as_str(), out[0].primary, out[1].primary),
            ("L", true, false)
        );
        let out = arrange(vec![
            raw("A", 0, 0, 10, 10, true),
            raw("B", 10, 0, 10, 10, true),
        ]);
        assert_eq!(out.iter().filter(|m| m.primary).count(), 1);
        assert_eq!(out[0].id, "A");
    }

    #[test]
    fn empty_and_zero_sized_dropped_and_long_ids_stay_bounded() {
        assert!(arrange(vec![]).is_empty());
        assert!(arrange(vec![raw("A", 0, 0, 0, 10, true)]).is_empty());
        let long = "é".repeat(MAX_MONITOR_ID_BYTES); // 2 byte per huruf: harus dipotong di batas huruf
        let out = arrange(vec![raw(&long, 0, 0, 10, 10, true)]);
        let (prefix, suffix) = out[0].id.rsplit_once('~').unwrap();
        assert!(!prefix.is_empty() && prefix.chars().all(|c| c == 'é'));
        assert_eq!(suffix.len(), 16);
        assert!(out[0].id.len() <= MAX_MONITOR_ID_BYTES);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn host_provider_is_unsupported() {
        assert!(Provider::new().is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_monitors_single_1920x1080() {
        assert!(
            std::env::var_os("DISPLAY").is_some(),
            "DISPLAY is unset: tes ini wajib dijalankan di Xvfb"
        );
        let p = Provider::new().unwrap();
        let m = p.monitors().unwrap();
        assert_eq!(m.len(), 1, "{m:?}");
        assert_eq!(
            (m[0].x, m[0].y, m[0].w, m[0].h),
            (0, 0, 1920, 1080),
            "{m:?}"
        );
        assert!(m[0].primary && !m[0].id.is_empty());
        eprintln!("monitor Xvfb id = {}", m[0].id);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_monitors_watch_does_not_panic() {
        assert!(
            std::env::var_os("DISPLAY").is_some(),
            "DISPLAY is unset: tes ini wajib dijalankan di Xvfb"
        );
        let p = Provider::new().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        p.watch(tx);
        // Tanpa perubahan konfigurasi tidak ada pemberitahuan; utas tidak boleh mati-panik/mengirim palsu.
        assert!(rx
            .recv_timeout(std::time::Duration::from_millis(600))
            .is_err());
    }
}
