//! Connect Explorer and Finder to the existing direct transfer engine.
//! The WebView never supplies paths for this channel or receives file grants.
use crate::{app_rt::Rt, runtime::StateHook};
#[cfg(target_os = "macos")]
use platform_macos::edge_drop::{self, Edge};
#[cfg(windows)]
use platform_windows::edge_drop::{self, Edge};
use std::{
    io,
    path::PathBuf,
    sync::{mpsc, Arc},
    thread,
};
mod across;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_notification::NotificationExt;
use tetituts::engine::api::{hexid, DragNotice, EngineCommand, FileEdge, Reply};

fn feedback<R: Runtime>(app: &AppHandle<R>, message: &str, offer: Option<String>) {
    if let Some(rt) = app.try_state::<Rt>() {
        // A failure has no transfer to open in Sharing. The app offers help instead.
        rt.notice(
            if offer.is_some() {
                "edge_send"
            } else {
                "edge_send_failed"
            },
            message,
        );
    }
    // Keep file names and device names out of lock-screen notifications.
    let mut alert = app.notification().builder().title("Tetituts");
    if let Some(id) = offer {
        alert = alert
            .extra("offer", id)
            .body("File transfer requested. Open Sharing to check progress or cancel.");
    } else if matches!(message, across::NO_MOVEMENT | across::INVALID_FOLDER) {
        alert = alert.body(message);
    } else {
        alert = alert.body("Files were not sent. Check the destination, the connection and the file access in Devices.");
    }
    if let Err(err) = alert.show() {
        eprintln!("Tetituts: edge notification unavailable: {err}");
    }
}

pub fn install<R: Runtime>(
    app: &AppHandle<R>,
    rt: &Rt,
    notices: mpsc::Receiver<DragNotice>,
) -> io::Result<StateHook> {
    let replies = across::listen(rt.engine.clone(), notices)?;
    let (config, updates) = mpsc::channel();
    let (queue, requests) =
        mpsc::sync_channel::<(FileEdge, Vec<PathBuf>, Option<Arc<edge_drop::Gesture>>)>(8);
    let engine = rt.engine.clone();
    let handle = app.clone();
    thread::Builder::new()
        .name("tetituts-edge-send".into())
        .spawn(move || {
            for (edge, paths, gesture) in requests {
                let name = edge.name.clone();
                let count = paths.len();
                let item = if count == 1 { "item" } else { "items" };
                if paths.iter().any(|p| {
                    p.to_str()
                        .is_none_or(|s| crate::ipc::check_abs_path("paths", s).is_err())
                }) {
                    feedback(
                        &handle,
                        "Choose local files in Finder or Explorer and drag again.",
                        None,
                    );
                    continue;
                }
                let command = if let Some(gesture) = gesture {
                    match across::track(&engine, &edge, &gesture, count, &replies) {
                        Ok(Some(offer)) => EngineCommand::SendDroppedFiles {
                            edge: Box::new(edge),
                            offer,
                            paths,
                        },
                        Ok(None) => continue,
                        Err(message) => {
                            feedback(&handle, &message, None);
                            continue;
                        }
                    }
                } else {
                    EngineCommand::SendEdgeFiles {
                        edge: Box::new(edge),
                        paths,
                    }
                };
                match engine.call(command) {
                    Ok(Reply::Offer { offer }) => feedback(
                        &handle,
                        &format!("Requested transfer of {count} {item} to {name}."),
                        Some(hexid::encode(&offer)),
                    ),
                    Err(err) => feedback(&handle, &err.message, None),
                    _ => feedback(&handle, "Could not start this transfer.", None),
                }
            }
        })?;
    let handle = app.clone();
    thread::Builder::new()
        .name("tetituts-edge-source".into())
        .spawn(move || {
            if let Err(err) = edge_drop::run(updates, move |edge, paths, gesture| {
                queue.try_send((edge, paths, gesture)).is_ok()
            }) {
                eprintln!("Tetituts: screen edge unavailable: {err}");
                feedback(
                    &handle,
                    "Tetituts could not register the screen edge. Restart Tetituts or use Sharing.",
                    None,
                );
            }
        })?;
    let mut current = Vec::new();
    Ok(Box::new(move |state| {
        #[cfg(target_os = "macos")]
        if !state.session_blocked
            && state.peers.iter().any(|peer| {
                peer.online
                    && !peer.pending_pair
                    && peer.options.files.allow_drop
                    && peer.my_perms.files_receive
                    && peer.their_perms.files_send
            })
        {
            platform_macos::folder_drop::request_finder_access();
        }
        let next = state.file_edges();
        if current == next {
            return;
        }
        current = next;
        let targets = current
            .iter()
            .filter(|e| cfg!(windows) || e.cross_screen)
            .map(|e| Edge {
                monitor: e.source.clone(),
                side: e.side,
                start: e.start,
                end: e.end,
                binding: e.clone(),
                #[cfg(target_os = "macos")]
                continuous: e.cross_screen,
                #[cfg(windows)]
                trigger: if e.cross_screen {
                    edge_drop::Trigger::CrossScreen
                } else if e.on_contact {
                    edge_drop::Trigger::Contact
                } else {
                    edge_drop::Trigger::Release
                },
            })
            .collect();
        let _ = config.send(targets);
    }))
}
