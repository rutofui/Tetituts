use super::{build, History};
use crate::app_rt::Rt;
use crate::ipc::{state_unavailable, unavailable, unexpected};
use std::fmt::Write;
use tetituts::engine::api::{AppState, EdgeAttempt, EngineCommand, EngineError, Reply};

// Only numeric version components may enter a report, never the OS banner.
pub(super) fn numeric_version(raw: &str) -> Option<[u32; 3]> {
    let mut parts = raw
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .find(|s| s.contains('.') && s.starts_with(|c: char| c.is_ascii_digit()))?
        .split('.');
    Some([
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next().unwrap_or("0").parse().ok()?,
    ])
}

fn os_version() -> Option<[u32; 3]> {
    use std::process::Command;
    #[cfg(windows)]
    let output = {
        use std::os::windows::process::CommandExt;
        Command::new("cmd.exe")
            .args(["/d", "/c", "ver"])
            .creation_flags(0x08000000)
            .output()
    };
    #[cfg(target_os = "macos")]
    let output = Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output();
    #[cfg(target_os = "linux")]
    let output = Command::new("/usr/bin/uname").arg("-r").output();
    numeric_version(&String::from_utf8_lossy(&output.ok()?.stdout))
}

pub(super) fn render(
    s: &AppState,
    version: Option<[u32; 3]>,
    attempts: &[EdgeAttempt],
    h: &History,
) -> String {
    let version = version.map_or_else(|| "unknown".into(), |[a, b, c]| format!("{a}.{b}.{c}"));
    let mut out = format!("Tetituts {} OS version {version}\n", build());
    let _ = writeln!(
        out,
        "controller={} listening={} shared_pointer={} session_blocked={} logging={}",
        s.me.controller,
        s.me.listening,
        s.settings.shared_pointer,
        s.session_blocked,
        s.settings.diagnostics
    );
    let _ = writeln!(out, "permissions {:?}", s.os_permissions);
    for peer in &s.peers {
        let number = h.peers.0.get(&peer.id).copied().unwrap_or_default();
        let _ = write!(out, "peer#{number} connected={}", peer.online);
        if let Some(route) = peer.route.filter(|_| peer.online) {
            let _ = write!(out, " route={:?} class={:?}", route.kind, route.class);
            if let Some(direct) = route.direct {
                let _ = write!(out, " direct={direct}");
            }
            if let Some(ms) = route.rtt_ms {
                let _ = write!(out, " rtt_ms<={ms}");
            }
        } else {
            out.push_str(" route=none");
        }
        out.push('\n');
    }
    let screens: usize = s.layout.doc.devices.iter().map(|d| d.monitors.len()).sum();
    let _ = writeln!(
        out,
        "layout screens={screens} directed_edges={}",
        s.layout.routes.len()
    );
    let _ = writeln!(out, "edge attempts ({})", attempts.len());
    for a in attempts {
        let _ = writeln!(out, "{a:?}");
    }
    out.push_str("recent notices\n");
    for code in &h.notices {
        let _ = writeln!(out, "{}", code.get());
    }
    out.push_str("local log tail (this run)\n");
    for line in &h.tail {
        out.push_str(line);
    }
    out
}

pub(crate) fn copy(rt: &Rt) -> Result<(), EngineError> {
    let state = rt.state().ok_or_else(state_unavailable)?;
    let Reply::EdgeAttempts { attempts } = rt.call(EngineCommand::GetEdgeAttempts)? else {
        return Err(unexpected());
    };
    let version = os_version();
    let report = {
        let mut history = rt
            .diagnostics
            .history
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for peer in &state.peers {
            history.peers.number(peer.id);
        }
        render(&state, version, &attempts, &history)
    };
    rt.done(EngineCommand::CopyDiagnostics(report))
}

#[tauri::command(async)]
pub fn copy_diagnostics(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    copy(&rt)
}

#[tauri::command(async)]
pub fn open_log_folder(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    let dir = rt.profile_dir.join("logs");
    crate::profile::private_directory(&dir)
        .map_err(|_| unavailable("Could not open the log folder."))?;
    let current = dir.join(super::CURRENT);
    crate::cmd_state::reveal_path(
        if current.is_file() { &current } else { &dir },
        "logs_unavailable",
    )
}
