//! Daftar monitor wayland (WS-72 S-MON).
//!
//! KONSTRUKTOR BEKU: `wayland::monitors::Provider::new() -> io::Result<Provider>`  (impl `MonitorProvider`)
//!
//! Sumber (linux): `wl_output` (v4: event `name`, mis. "DP-1") + `zxdg_output_manager_v1` untuk posisi
//! dan ukuran LOGIS. Utas `wl-monitors` memegang antrean event, menjaga snapshot terbaru, dan
//! mengirim `()` ke pengamat bila snapshot berubah. `monitors()` hanya membaca snapshot itu.
//!
//! RUANG KOORDINAT: x, y, w, h adalah koordinat LOGIS compositor (xdg_output logical_position/size),
//! ruang yang sama dengan zona portal InputCapture (`GetZones`) yang dipakai capture.rs untuk
//! Barrier. Keduanya harus tetap satu ruang; jangan mengganti ke piksel fisik.
//!
//! Catatan perilaku:
//! - Wayland tidak punya monitor "primer": `primary` = keluaran di (0,0), bila tak ada yang pertama
//!   menurut urutan id. Tepat satu `primary` bila daftar tidak kosong.
//! - Urutan: naik menurut `id` (stabil antarpanggilan).
//! - `id` = nama keluaran (wl_output v4 `name`, atau xdg_output `name`). Tanpa nama (compositor lama)
//!   dipakai fallback "make-model@x,y" yang TIDAK stabil bila monitor dipindah; dicatat ke stderr.
//! - `scale_milli`: rasio piksel mode saat ini / ukuran logis bila keduanya ada (mencakup fractional
//!   scale: wl_output.scale hanya bilangan bulat, mis. 2 untuk 1.5); selain itu `scale`x1000.
//!   Batas: ukuran logis dibulatkan compositor, jadi rasio bisa meleset beberapa milli.
//! - Keluaran yang dicerminkan (mirror) tumpang tindih di ruang logis; D-11 tidak ditegakkan di sini.
//! - Utas tidak dihentikan saat `Provider` di-drop (hidup selama proses; berhenti bila koneksi putus).

use std::io;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use tetituts::ports::MonitorProvider;
use tetituts::proto::{MonitorInfo, MAX_MONITOR_ID_BYTES};

#[cfg(target_os = "linux")]
mod live;

/// Keadaan satu keluaran yang dikumpulkan dari event wl_output/xdg_output.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) struct OutputState {
    pub name: Option<String>,
    pub make: String,
    pub model: String,
    /// wl_output.geometry x,y (dipakai bila xdg_output tak ada).
    pub geo_pos: (i32, i32),
    /// transform memutar 90/270 (menukar sumbu mode).
    pub rotated: bool,
    /// Mode saat ini (piksel).
    pub mode: Option<(i32, i32)>,
    pub scale: i32,
    pub logical_pos: Option<(i32, i32)>,
    pub logical_size: Option<(i32, i32)>,
    /// Sudah menerima `done` sekali; sebelumnya keadaan belum utuh.
    pub ready: bool,
}

impl Default for OutputState {
    fn default() -> Self {
        OutputState {
            name: None,
            make: String::new(),
            model: String::new(),
            geo_pos: (0, 0),
            rotated: false,
            mode: None,
            scale: 1,
            logical_pos: None,
            logical_size: None,
            ready: false,
        }
    }
}

fn truncate_to(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut n = max;
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        s.truncate(n);
    }
    s
}

fn truncate_id(s: String) -> String {
    truncate_to(s, MAX_MONITOR_ID_BYTES)
}

/// `(id, dari_fallback)`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn output_id(o: &OutputState, pos: (i32, i32)) -> (String, bool) {
    match o.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => (truncate_id(n.to_string()), false),
        None => {
            let mm = format!("{} {}", o.make.trim(), o.model.trim());
            let mm = mm.trim();
            let mm = if mm.is_empty() { "output" } else { mm };
            (truncate_id(format!("{mm}@{},{}", pos.0, pos.1)), true)
        }
    }
}

fn info(o: &OutputState) -> Option<MonitorInfo> {
    let pos = o.logical_pos.unwrap_or(o.geo_pos);
    let mode = o
        .mode
        .filter(|&(w, h)| w > 0 && h > 0)
        .map(|(w, h)| if o.rotated { (h, w) } else { (w, h) });
    let scale = i64::from(o.scale.max(1));
    let logical = o.logical_size.filter(|&(w, h)| w > 0 && h > 0);
    let (w, h) = match (logical, mode) {
        (Some(l), _) => l,
        (None, Some((mw, mh))) => (
            (i64::from(mw) / scale) as i32,
            (i64::from(mh) / scale) as i32,
        ),
        (None, None) => return None,
    };
    if w <= 0 || h <= 0 {
        return None;
    }
    let mut scale_milli = (scale * 1000).min(8000) as u32;
    if let Some((mw, _)) = mode {
        let lw = i64::from(w);
        let ratio = (i64::from(mw) * 1000 + lw / 2) / lw;
        if (250..=8000).contains(&ratio) {
            scale_milli = ratio as u32;
        }
    }
    Some(MonitorInfo {
        id: output_id(o, pos).0,
        x: pos.0,
        y: pos.1,
        w: w as u32,
        h: h as u32,
        scale_milli,
        primary: false,
    })
}

/// Merakit daftar akhir: hanya keluaran `ready` berukuran jelas, urut menurut id (id kembar diberi
/// akhiran `#n`), `primary` = (0,0) atau yang pertama.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn assemble(outs: &[OutputState]) -> Vec<MonitorInfo> {
    let mut v: Vec<MonitorInfo> = outs.iter().filter(|o| o.ready).filter_map(info).collect();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    let mut seen = std::collections::HashSet::new();
    for m in &mut v {
        let base = m.id.clone();
        let mut n = 1;
        while !seen.insert(m.id.clone()) {
            n += 1;
            let suffix = format!("#{n}");
            m.id = truncate_to(base.clone(), MAX_MONITOR_ID_BYTES - suffix.len()) + &suffix;
        }
    }
    let p = v.iter().position(|m| m.x == 0 && m.y == 0).unwrap_or(0);
    if let Some(m) = v.get_mut(p) {
        m.primary = true;
    }
    v
}

/// Snapshot terbaru + pengamat; dibagi dengan utas event.
#[derive(Default)]
pub(crate) struct Shared {
    snap: Mutex<Vec<MonitorInfo>>,
    subs: Mutex<Vec<Sender<()>>>,
}

impl Shared {
    /// Simpan snapshot baru; beri tahu pengamat hanya bila berubah. Pengamat yang putus dibuang.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn publish(&self, new: Vec<MonitorInfo>) {
        {
            let mut s = self.snap.lock().unwrap_or_else(|e| e.into_inner());
            if *s == new {
                return;
            }
            *s = new;
        }
        self.subs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|tx| tx.send(()).is_ok());
    }
}

pub struct Provider {
    shared: Arc<Shared>,
    #[cfg(target_os = "linux")]
    _connection: super::connection::Listener,
}

impl Provider {
    /// Linux: sambung ke compositor dan isi snapshot awal (galat sambung -> `Err`). Selain itu: kerangka kosong.
    pub fn new() -> io::Result<Provider> {
        let shared = Arc::new(Shared::default());
        #[cfg(target_os = "linux")]
        let connection = super::connection::connect({
            let shared = shared.clone();
            move |conn| live::start(shared, conn)
        })?;
        Ok(Provider {
            shared,
            #[cfg(target_os = "linux")]
            _connection: connection,
        })
    }
}

impl MonitorProvider for Provider {
    fn monitors(&self) -> io::Result<Vec<MonitorInfo>> {
        Ok(self
            .shared
            .snap
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    fn watch(&self, changed: Sender<()>) {
        self.shared
            .subs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(changed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(
        name: Option<&str>,
        pos: (i32, i32),
        size: (i32, i32),
        mode: (i32, i32),
        scale: i32,
    ) -> OutputState {
        OutputState {
            name: name.map(str::to_string),
            logical_pos: Some(pos),
            logical_size: Some(size),
            mode: Some(mode),
            scale,
            ready: true,
            ..Default::default()
        }
    }

    #[test]
    fn sorted_by_id_primary_at_origin() {
        let v = assemble(&[
            out(Some("HDMI-1"), (1920, 0), (1920, 1080), (1920, 1080), 1),
            out(Some("DP-1"), (0, 0), (1920, 1080), (1920, 1080), 1),
        ]);
        assert_eq!(
            v.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["DP-1", "HDMI-1"]
        );
        assert_eq!(
            v.iter().map(|m| m.primary).collect::<Vec<_>>(),
            [true, false]
        );
    }

    #[test]
    fn primary_first_when_none_at_origin() {
        let v = assemble(&[
            out(Some("B"), (100, 0), (10, 10), (10, 10), 1),
            out(Some("A"), (-50, 0), (10, 10), (10, 10), 1),
        ]);
        assert!(v[0].primary && !v[1].primary);
        assert_eq!(v[0].id, "A");
    }

    #[test]
    fn empty_has_no_primary() {
        assert!(assemble(&[]).is_empty());
    }

    #[test]
    fn not_ready_or_sizeless_skipped() {
        let mut a = out(Some("A"), (0, 0), (10, 10), (10, 10), 1);
        a.ready = false;
        let mut b = out(Some("B"), (0, 0), (10, 10), (10, 10), 1);
        b.logical_size = None;
        b.mode = None;
        assert!(assemble(&[a, b]).is_empty());
    }

    #[test]
    fn fractional_scale_from_ratio() {
        // wl_output.scale=2 (pembulatan ke atas) tetapi logis 2560 dari 3840 px -> 1.5
        let v = assemble(&[out(Some("eDP-1"), (0, 0), (2560, 1440), (3840, 2160), 2)]);
        assert_eq!(v[0].scale_milli, 1500);
        assert_eq!((v[0].w, v[0].h), (2560, 1440));
    }

    #[test]
    fn integer_scale_without_mode() {
        let mut o = out(Some("X"), (0, 0), (960, 540), (0, 0), 2);
        o.mode = None;
        assert_eq!(assemble(&[o])[0].scale_milli, 2000);
    }

    #[test]
    fn rotated_swaps_mode_axes() {
        let mut o = out(Some("R"), (0, 0), (1080, 1920), (1920, 1080), 1);
        o.rotated = true;
        assert_eq!(assemble(&[o])[0].scale_milli, 1000);
    }

    #[test]
    fn invalid_scale_cannot_produce_a_zero_width_monitor() {
        let o = OutputState {
            mode: Some((1, 2)),
            scale: 8,
            ready: true,
            ..Default::default()
        };
        assert!(assemble(&[o]).is_empty());
    }

    #[test]
    fn no_xdg_falls_back_to_wl_geometry() {
        let o = OutputState {
            name: Some("DP-2".into()),
            geo_pos: (1920, 0),
            mode: Some((3840, 2160)),
            scale: 2,
            ready: true,
            ..Default::default()
        };
        let m = &assemble(&[o])[0];
        assert_eq!(
            (m.x, m.y, m.w, m.h, m.scale_milli),
            (1920, 0, 1920, 1080, 2000)
        );
    }

    #[test]
    fn fallback_id_make_model_pos() {
        let mut o = out(None, (10, 20), (100, 100), (100, 100), 1);
        o.make = "ACME".into();
        o.model = " M1 ".into();
        assert_eq!(output_id(&o, (10, 20)), ("ACME M1@10,20".to_string(), true));
        o.make.clear();
        o.model.clear();
        assert_eq!(output_id(&o, (1, 2)).0, "output@1,2");
        o.name = Some("  ".into());
        assert!(output_id(&o, (1, 2)).1);
    }

    #[test]
    fn duplicate_ids_get_suffix_and_stay_bounded() {
        let long = "x".repeat(100);
        let v = assemble(&[
            out(Some(&long), (0, 0), (10, 10), (10, 10), 1),
            out(Some(&long), (10, 0), (10, 10), (10, 10), 1),
            out(Some("A"), (20, 0), (10, 10), (10, 10), 1),
            out(Some("A"), (30, 0), (10, 10), (10, 10), 1),
        ]);
        let ids: std::collections::HashSet<_> = v.iter().map(|m| m.id.clone()).collect();
        assert_eq!(ids.len(), 4);
        assert!(v.iter().all(|m| m.id.len() <= MAX_MONITOR_ID_BYTES));
        assert_eq!(v.iter().filter(|m| m.primary).count(), 1);
    }

    #[test]
    fn publish_notifies_only_on_change_and_drops_dead() {
        let s = Shared::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let (tx2, rx2) = std::sync::mpsc::channel();
        drop(rx2);
        s.subs.lock().unwrap().extend([tx, tx2]);
        let v = assemble(&[out(Some("A"), (0, 0), (10, 10), (10, 10), 1)]);
        s.publish(v.clone());
        assert!(rx.try_recv().is_ok());
        s.publish(v);
        assert!(rx.try_recv().is_err());
        assert_eq!(s.subs.lock().unwrap().len(), 1);
    }

    #[test]
    fn provider_host_behaviour() {
        // Non-linux: kerangka kosong. Linux tanpa compositor: Err; dengan compositor: Ok.
        match Provider::new() {
            Ok(p) => {
                let (tx, _rx) = std::sync::mpsc::channel();
                p.watch(tx);
                let _ = p.monitors().unwrap();
            }
            Err(_) if cfg!(target_os = "linux") => {}
            Err(e) => panic!("{e}"),
        }
    }
}
