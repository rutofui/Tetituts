use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{
    Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

const MAX_MONITORS: usize = 32;
static IDENTIFYING: AtomicBool = AtomicBool::new(false);

struct IdentifyGuard;
impl Drop for IdentifyGuard {
    fn drop(&mut self) {
        IDENTIFYING.store(false, Ordering::Release);
    }
}

pub fn identifying() -> bool {
    IDENTIFYING.load(Ordering::Acquire)
}

pub fn ordered_monitors(window: &WebviewWindow) -> Result<Vec<tauri::window::Monitor>, String> {
    let mut screens: Vec<_> = window
        .available_monitors()
        .map_err(|error| format!("Monitor tidak dapat dibaca: {error}"))?
        .into_iter()
        .filter(|monitor| monitor.size().width > 0 && monitor.size().height > 0)
        .collect();
    screens.sort_unstable_by_key(|monitor| {
        (
            monitor.position().x,
            monitor.position().y,
            monitor.size().width,
            monitor.size().height,
        )
    });
    screens.dedup_by_key(|monitor| {
        (
            monitor.position().x,
            monitor.position().y,
            monitor.size().width,
            monitor.size().height,
        )
    });
    Ok(screens)
}

#[tauri::command]
pub async fn identify_monitors(window: WebviewWindow) -> Result<usize, String> {
    if IDENTIFYING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return Err("Identifikasi monitor sedang berlangsung.".into());
    }
    let guard = IdentifyGuard;
    if window
        .state::<crate::peer::DeviceRuntime>()
        .has_active_session()
    {
        return Err("Hentikan sesi aktif sebelum mengidentifikasi monitor.".into());
    }
    let screens = ordered_monitors(&window)?;
    if screens.is_empty() {
        return Err("Tidak ada monitor aktif yang terdeteksi.".into());
    }
    if screens.len() > MAX_MONITORS {
        return Err("Terlalu banyak monitor untuk diidentifikasi.".into());
    }

    let mut overlays: Vec<WebviewWindow> = Vec::new();
    for (index, monitor) in screens.iter().enumerate() {
        let result = (|| -> tauri::Result<WebviewWindow> {
            let overlay = WebviewWindowBuilder::new(
                &window,
                format!("identify-{}", index + 1),
                WebviewUrl::App(format!("identify.html?number={}", index + 1).into()),
            )
            .title("Identifikasi monitor")
            .decorations(false)
            .resizable(false)
            .focused(false)
            .focusable(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .visible(false)
            .build()?;
            // Size and position use the monitor's physical coordinates, including mixed DPI displays.
            let side = ((180.0 * monitor.scale_factor()).round() as u32)
                .min(monitor.size().width)
                .min(monitor.size().height)
                .max(1);
            let x = i64::from(monitor.position().x) + i64::from((monitor.size().width - side) / 2);
            let y = i64::from(monitor.position().y) + i64::from((monitor.size().height - side) / 2);
            let setup = overlay
                .set_ignore_cursor_events(true)
                .and_then(|_| overlay.set_size(PhysicalSize::new(side, side)))
                .and_then(|_| {
                    overlay.set_position(PhysicalPosition::new(
                        x.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
                        y.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
                    ))
                })
                .and_then(|_| overlay.show());
            if let Err(error) = setup {
                let _ = overlay.destroy();
                return Err(error);
            }
            Ok(overlay)
        })();
        match result {
            Ok(overlay) => overlays.push(overlay),
            Err(error) => {
                for overlay in overlays {
                    let _ = overlay.destroy();
                }
                return Err(format!("Identifikasi monitor gagal: {error}"));
            }
        }
    }
    let count = overlays.len();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(4));
        for overlay in overlays {
            let _ = overlay.destroy();
        }
        drop(guard);
    });
    Ok(count)
}
