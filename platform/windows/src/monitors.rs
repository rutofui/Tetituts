//! Monitor dan DPI per monitor (EnumDisplayMonitors, pola prototypes/windows). `monitors()` =
//! `monitor_layout::arrange(&physical())` (ruang logis, D-11); `physical()` = piksel fisik dengan id
//! stabil, dipakai `inject`, `capture`, `cursor`; `watch` = polling 2 detik.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `monitors::Provider::new() -> io::Result<Provider>` (impl `MonitorProvider`).
//! Pengisi: WS-70. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;
use std::ptr::{from_mut, null, null_mut};
use std::sync::mpsc::Sender;
use std::time::Duration;

use tetituts::ports::MonitorProvider;
use tetituts::proto::MonitorInfo;
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, DISPLAY_DEVICEW, HDC, HMONITOR,
    MONITORINFOEXW,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EDD_GET_DEVICE_INTERFACE_NAME, MONITORINFOF_PRIMARY,
};

use crate::monitor_layout::{self, PhysicalMonitor, BASE_DPI};

/// Jeda polling `watch` (lihat catatan di `watch`).
const POLL: Duration = Duration::from_secs(2);

pub struct Provider {
    _private: (),
}

impl Provider {
    pub fn new() -> io::Result<Provider> {
        Ok(Provider { _private: () })
    }
}

/// Memulihkan konteks DPI thread saat keluar dari lingkup.
struct DpiScope(DPI_AWARENESS_CONTEXT);

impl DpiScope {
    /// Thread ini sementara Per-Monitor-V2 agar rect/DPI yang dibaca adalah piksel fisik sebenarnya
    /// (pola prototypes/windows/src/windows.rs). `None` bila OS menolak (Windows < 10 1703).
    fn per_monitor_v2() -> Option<DpiScope> {
        // Panggilan tanpa prasyarat; mengembalikan konteks lama atau NULL bila gagal.
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        (!previous.is_null()).then_some(DpiScope(previous))
    }
}

impl Drop for DpiScope {
    fn drop(&mut self) {
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    data: LPARAM,
) -> BOOL {
    // `data` menunjuk Vec milik `physical`, hidup selama EnumDisplayMonitors (sinkron).
    let monitors = unsafe { &mut *(data as *mut Vec<HMONITOR>) };
    monitors.push(monitor);
    1
}

fn utf16(units: &[u16]) -> String {
    String::from_utf16_lossy(units.split(|&u| u == 0).next().unwrap_or_default())
}

/// Path antarmuka perangkat monitor fisik (`\\?\DISPLAY#<produk>#<instans>#{guid}`) untuk adaptor
/// `device_name` (`\\.\DISPLAYn`); `None` bila OS tidak memberi monitor (mis. adaptor tanpa layar).
fn interface_path(device_name: &[u16; 32]) -> Option<String> {
    const DISPLAY_DEVICE_ACTIVE: u32 = 0x0000_0001;
    let mut fallback: Option<String> = None;
    for dev_num in 0..32u32 {
        let mut dd = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // device_name berakhir NUL (dari MONITORINFOEXW); dd diinisialisasi dengan cb benar.
        let ok = unsafe {
            EnumDisplayDevicesW(
                device_name.as_ptr(),
                dev_num,
                &mut dd,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        };
        if ok == 0 {
            break;
        }
        let id = utf16(&dd.DeviceID);
        if id.is_empty() {
            continue;
        }
        if (dd.StateFlags & DISPLAY_DEVICE_ACTIVE) != 0 {
            return Some(id);
        }
        if fallback.is_none() {
            fallback = Some(id);
        }
    }
    fallback
}

/// Monitor aktif dalam piksel fisik desktop virtual (Per-Monitor-V2). ID dan
/// urutannya sama dengan `Provider::monitors()`.
///
/// Id = `monitor_layout::stable_device_id(device interface path)`, yaitu `DISPLAY#<kode produk>#
/// <instans/port>` tanpa GUID kelas: stabil antar boot dan urutan colok, tetapi instans bergantung
/// pada port keluaran GPU, jadi memindah kabel ke port lain dapat mengubah id (batas; id lama
/// dianggap monitor baru). Bila `EnumDisplayDevicesW` gagal dipakai `szDevice` (`\\.\DISPLAYn`),
/// yang TIDAK stabil antar urutan colok.
pub fn physical() -> io::Result<Vec<PhysicalMonitor>> {
    let scope = DpiScope::per_monitor_v2();
    let per_monitor = scope.is_some();
    let mut handles = Vec::<HMONITOR>::new();
    // Enumerasi sinkron; callback hanya meminjam `handles` selama panggilan ini.
    let ok = unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect_monitor),
            (&mut handles as *mut Vec<HMONITOR>) as LPARAM,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut out = Vec::with_capacity(handles.len());
    for handle in handles {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // `info` berukuran sesuai cbSize; monitor yang baru dicabut membuat ini gagal: lewati.
        if unsafe { GetMonitorInfoW(handle, from_mut(&mut info).cast()) } == 0 {
            continue;
        }
        let rect = info.monitorInfo.rcMonitor;
        let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
        let hr = if per_monitor {
            unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
        } else {
            -1
        };
        let id = match interface_path(&info.szDevice) {
            Some(path) => monitor_layout::stable_device_id(&path),
            None => utf16(&info.szDevice),
        };
        out.push(PhysicalMonitor {
            id,
            x: rect.left,
            y: rect.top,
            w: (rect.right - rect.left).max(1) as u32,
            h: (rect.bottom - rect.top).max(1) as u32,
            dpi: if hr == 0 && dpi_x != 0 {
                dpi_x
            } else {
                BASE_DPI
            },
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        });
    }
    monitor_layout::sort_stable(&mut out);
    monitor_layout::dedupe_ids(&mut out);
    Ok(out)
}

impl MonitorProvider for Provider {
    fn monitors(&self) -> io::Result<Vec<MonitorInfo>> {
        Ok(monitor_layout::arrange(&physical()?))
    }

    /// Polling tiap 2 detik yang membandingkan `physical()` dengan pembacaan sebelumnya, bukan
    /// jendela pesan tersembunyi (`WM_DISPLAYCHANGE`/`WM_DPICHANGED`): tanpa kelas jendela, loop
    /// pesan, dan siklus hidup HWND yang tak bisa diuji tanpa mesin Windows; EnumDisplayMonitors
    /// murah, dan jeda 2 detik sekaligus menjadi debounce (K-3). Perubahan antar pembacaan ke-n dan
    /// ke-n+1 digabung menjadi satu `()`. Thread berhenti saat `send` gagal (penerima di-drop).
    ///
    /// BATAS (n-2): `std::sync::mpsc::Sender` tidak bisa memberi tahu bahwa penerima sudah di-drop
    /// tanpa mengirim; kontrak `watch(Sender<()>)` (K-8) tidak membawa pegangan `Watch`/flag. Jadi
    /// bila penerima di-drop dan tampilan tidak pernah berubah lagi, thread polling (satu per
    /// pemanggilan `watch`, bangun tiap 2 detik, murah) hidup sampai proses keluar; ia berhenti pada
    /// perubahan monitor berikutnya. Pemanggil cukup memanggil `watch` sekali per proses.
    /// Kegagalan membaca sesaat (mis. monitor sedang dicabut) dilewati, tidak dianggap perubahan.
    fn watch(&self, changed: Sender<()>) {
        let spawned = std::thread::Builder::new()
            .name("tetituts-monitor-watch".into())
            .spawn(move || {
                let mut last = physical().ok();
                loop {
                    std::thread::sleep(POLL);
                    let Ok(now) = physical() else { continue };
                    if last.as_ref() != Some(&now) {
                        last = Some(now);
                        if changed.send(()).is_err() {
                            return;
                        }
                    }
                }
            });
        // Kontrak `watch` tidak punya galat: tanpa thread, tidak ada pemberitahuan (tetap aman).
        drop(spawned);
    }
}
