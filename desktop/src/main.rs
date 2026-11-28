use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use tauri::{Manager, WebviewWindow};
use tetituts::layout::{Availability, Geometry, Monitor, MonitorId, Rect};

mod identify;
mod lan;
#[cfg(target_os = "macos")]
mod macos_input;
mod peer;
#[cfg(target_os = "windows")]
mod windows_input;
#[cfg(target_os = "linux")]
mod x11_input;

const MAP_WIDTH: i64 = 900;
const MAP_HEIGHT: i64 = 500;

#[derive(Serialize)]
struct ScreenCard {
    id: usize,
    pc: &'static str,
    name: String,
    x: i64,
    y: i64,
    w: i64,
    h: i64,
}

#[derive(Serialize)]
struct Layout {
    topology: String,
    monitors: Vec<ScreenCard>,
}

#[derive(Deserialize, Serialize)]
struct Placement {
    topology: String,
    x: i64,
    y: i64,
}

fn config_path(window: &WebviewWindow) -> Result<PathBuf, String> {
    window
        .path()
        .app_config_dir()
        .map(|directory| directory.join("layout.json"))
        .map_err(|error| format!("Folder konfigurasi tidak tersedia: {error}"))
}

fn monitor_layout(window: &WebviewWindow) -> Result<Layout, String> {
    let screens: Vec<_> = identify::ordered_monitors(window)?
        .into_iter()
        .map(|monitor| {
            (
                i64::from(monitor.position().x),
                i64::from(monitor.position().y),
                i64::from(monitor.size().width),
                i64::from(monitor.size().height),
            )
        })
        .collect();
    let Some(left) = screens.first().map(|screen| screen.0) else {
        return Err("Tidak ada monitor aktif yang terdeteksi.".into());
    };
    let top = screens.iter().map(|screen| screen.1).min().unwrap();
    let right = screens.iter().map(|&(x, _, w, _)| x + w).max().unwrap();
    let bottom = screens.iter().map(|&(_, y, _, h)| y + h).max().unwrap();
    let scale = (700.0 / (right - left) as f64).min(360.0 / (bottom - top) as f64);
    let map = |coordinate: i64| (coordinate as f64 * scale).round() as i64;
    let topology = format!("{screens:?}");
    let monitors = screens
        .into_iter()
        .enumerate()
        .map(|(index, (x, y, w, h))| ScreenCard {
            id: index + 1,
            pc: "local",
            name: format!("{w} × {h} px"),
            x: map(x - left),
            y: map(y - top),
            w: map(x + w - left) - map(x - left),
            h: map(y + h - top) - map(y - top),
        })
        .collect();
    Ok(Layout { topology, monitors })
}

fn place(layout: &mut Layout, x: i64, y: i64) -> Result<(), String> {
    if !(0..MAP_WIDTH).contains(&x) || !(0..MAP_HEIGHT).contains(&y) {
        return Err("Posisi berada di luar area peta.".into());
    }
    let monitors = layout.monitors.iter().map(|card| Monitor {
        id: MonitorId {
            device: card.pc.into(),
            monitor: card.id.to_string(),
        },
        rect: Some(Rect {
            x: card.x + x,
            y: card.y + y,
            width: card.w,
            height: card.h,
        }),
        availability: Availability::Online,
    });
    if layout
        .monitors
        .iter()
        .any(|card| card.x + x + card.w > MAP_WIDTH || card.y + y + card.h > MAP_HEIGHT)
    {
        return Err("Sebagian monitor berada di luar area peta.".into());
    }
    Geometry::new(monitors.collect())
        .map_err(|error| format!("Tata letak tidak valid: {error:?}"))?;
    for card in &mut layout.monitors {
        card.x += x;
        card.y += y;
    }
    Ok(())
}

#[tauri::command]
fn get_layout(window: WebviewWindow) -> Result<Layout, String> {
    let mut layout = monitor_layout(&window)?;
    if let Ok(bytes) = fs::read(config_path(&window)?) {
        if let Ok(saved) = serde_json::from_slice::<Placement>(&bytes) {
            if saved.topology == layout.topology && place(&mut layout, saved.x, saved.y).is_ok() {
                eprintln!(
                    "Tetituts: {} monitor terdeteksi, posisi dipulihkan",
                    layout.monitors.len()
                );
                return Ok(layout);
            }
        }
    }
    place(&mut layout, 80, 70)?;
    eprintln!("Tetituts: {} monitor terdeteksi", layout.monitors.len());
    Ok(layout)
}

#[tauri::command]
fn save_layout(window: WebviewWindow, topology: String, x: i64, y: i64) -> Result<Layout, String> {
    let mut layout = monitor_layout(&window)?;
    if layout.topology != topology {
        return Err("Susunan monitor berubah. Klik Muat ulang monitor.".into());
    }
    place(&mut layout, x, y)?;
    let path = config_path(&window)?;
    let directory = path.parent().ok_or("Folder konfigurasi tidak tersedia.")?;
    let write = || -> Result<(), Box<dyn std::error::Error>> {
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut file, &Placement { topology, x, y })?;
        file.flush()?;
        file.persist(&path)?;
        Ok(())
    };
    write().map_err(|error| format!("Tata letak gagal disimpan: {error}"))?;
    Ok(layout)
}

fn main() {
    tauri::Builder::default()
        .manage(peer::DeviceRuntime::default())
        .manage(lan::LanRuntime::default())
        .setup(|_| {
            #[cfg(target_os = "macos")]
            eprintln!(
                "Tetituts: izin pengiriman input macOS {}",
                if macos_input::can_post() {
                    "tersedia"
                } else {
                    "belum tersedia"
                }
            );
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_layout,
            save_layout,
            peer::device_identity,
            peer::start_peer,
            peer::stop_peer,
            peer::peer_status,
            peer::send_test_input,
            lan::lan_devices,
            identify::identify_monitors
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let runtime = window.state::<peer::DeviceRuntime>();
                if runtime.has_active_session() {
                    api.prevent_close();
                    let _ = runtime.request_stop();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("gagal menjalankan Tetituts")
        .run(|handle, event| {
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                let runtime = handle.state::<peer::DeviceRuntime>();
                if runtime.has_active_session() {
                    api.prevent_exit();
                    let _ = runtime.request_stop();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_placement_preserves_monitor_spacing_and_rejects_outside_map() {
        let mut layout = Layout {
            topology: "two monitors".into(),
            monitors: [0, 300]
                .into_iter()
                .enumerate()
                .map(|(index, x)| ScreenCard {
                    id: index + 1,
                    pc: "local",
                    name: format!("Monitor {}", index + 1),
                    x,
                    y: 0,
                    w: 300,
                    h: 200,
                })
                .collect(),
        };

        assert!(place(&mut layout, 301, 30).is_err());
        assert_eq!(layout.monitors[0].x, 0);
        assert_eq!(layout.monitors[1].x, 300);

        place(&mut layout, 80, 70).unwrap();
        assert_eq!((layout.monitors[0].x, layout.monitors[0].y), (80, 70));
        assert_eq!((layout.monitors[1].x, layout.monitors[1].y), (380, 70));
    }
}
