//! Copy a published transfer item into a local file manager. The WebView
//! identifies a receipt, never a filesystem path. A second physical gesture
//! is required on the receiver. No remote message can start a local drag.

use crate::app_rt::Rt;
use crate::cmd_sharing::{current_item, published};
use crate::hex_arg::{OfferArg, PeerArg};
use crate::ipc::invalid;
use std::path::{Path, PathBuf};
use tauri::Manager;
use tetituts::engine::api::{AppState, DesktopSession, EngineError, TransferState};

pub(crate) fn mark_results(state: &mut AppState) {
    let enabled = state.settings.integrations.drag_native
        && state
            .backends
            .as_ref()
            .is_some_and(|b| b.desktop.session != DesktopSession::Headless);
    for t in &mut state.transfers {
        t.can_drag = enabled
            && !t.relay
            && t.saved_dir.is_some()
            && matches!(t.state, TransferState::Done { .. })
            && t.received_results()
                .is_some_and(|entries| entries.iter().any(|e| published(e).is_some()));
    }
}

fn receipt_path(
    state: &AppState,
    offer: OfferArg,
    peer: PeerArg,
    name: &str,
) -> Result<PathBuf, EngineError> {
    let unavailable = || invalid("This received item is no longer available for dragging.");
    if !state.settings.integrations.drag_native
        || tetituts::transfer_storage::validate_publish_name(name).is_err()
    {
        return Err(unavailable());
    }
    let transfer = state
        .transfers
        .iter()
        .find(|t| {
            t.offer == offer.offer_id()
                && t.peer == peer.device_id()
                && t.can_drag
                && !t.relay
                && matches!(t.state, TransferState::Done { .. })
        })
        .ok_or_else(unavailable)?;
    if !transfer
        .received_results()
        .is_some_and(|entries| entries.iter().any(|e| published(e) == Some(name)))
    {
        return Err(unavailable());
    }
    let dir = transfer.saved_dir.as_deref().ok_or_else(unavailable)?;
    Ok(dir.join(name))
}

fn item(
    state: &AppState,
    offer: OfferArg,
    peer: PeerArg,
    name: &str,
) -> Result<PathBuf, EngineError> {
    let path = receipt_path(state, offer, peer, name)?;
    let unavailable = || invalid("This received item is no longer available for dragging.");
    if !current_item(&path) {
        return Err(unavailable());
    }
    Ok(path)
}

// A copy belongs in a file manager. Releasing it over the source WebView
// must not replace a draft with the very file that the user just received.
// Reject this GTK drag before WebKit requests its URI list. Other widgets,
// including the WebView's own text selections, retain their default behavior.
#[cfg(target_os = "linux")]
pub(crate) fn exclude_own_copies(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    use gtk::prelude::*;

    window.with_webview(|view| {
        view.inner()
            .connect_drag_motion(|widget, context, _, _, time| {
                let Some(source) = context.drag_get_source_widget() else {
                    return false;
                };
                if widget.toplevel().as_ref() != Some(&source) {
                    return false;
                }
                context.drag_status(gtk::gdk::DragAction::empty(), time);
                true
            });
    })
}

fn start<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>, path: &Path) -> std::io::Result<()> {
    use std::io;
    if window.label() != crate::tray::MAIN_LABEL || !window.is_focused().unwrap_or(false) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    #[cfg(target_os = "windows")]
    {
        let hwnd = window.hwnd().map_err(io::Error::other)?;
        platform_windows::drag::Drag::new()?.copy(hwnd.0 as isize, path)
    }
    #[cfg(target_os = "macos")]
    {
        platform_macos::drag::Drag::new()?.copy(path)
    }
    #[cfg(target_os = "linux")]
    {
        let widget = window.gtk_window().map_err(io::Error::other)?;
        platform_linux::drag::Drag::new()?.copy(&widget, path)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    Err(io::ErrorKind::Unsupported.into())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn transfer_drag<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    offer: OfferArg,
    peer: PeerArg,
    entry: String,
) -> Result<(), EngineError> {
    let (tx, mut rx) = tauri::async_runtime::channel(1);
    let source = window.clone();
    let requested = std::time::Instant::now();
    let stopped = || {
        invalid(
            "Focus Tetituts and hold the mouse button as you drag. \
             You can also choose Show files and copy the item in your file manager.",
        )
    };
    // A receive folder can be on removable media or a network mount. Don't
    // block the WebView (including cancellation) on filesystem probes.
    let snapshot = {
        let rt = window.state::<Rt>();
        crate::cmd_sharing::require_sharing(&rt)?;
        rt.state().ok_or_else(stopped)?
    };
    let (path, entry) = tauri::async_runtime::spawn_blocking(move || {
        item(&snapshot, offer, peer, &entry).map(|path| (path, entry))
    })
    .await
    .map_err(|_| stopped())??;
    window.run_on_main_thread(move || {
        let run = || {
            let rt = source.state::<Rt>();
            crate::cmd_sharing::require_sharing(&rt)?;
            let snapshot = rt.state().ok_or_else(stopped)?;
            if requested.elapsed() > std::time::Duration::from_secs(1)
                || receipt_path(&snapshot, offer, peer, &entry)? != path {
                return Err(stopped());
            }
            match start(&source, &path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Err(stopped()),
                Err(_) => Err(invalid("Could not start the drag. Open the receiving folder and copy the item from there.")),
            }
        };
        let _ = tx.try_send(run());
    }).map_err(|_| stopped())?;
    rx.recv().await.ok_or_else(stopped)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hex_arg::HexId;
    use tetituts::engine::api::{BackendView, DesktopBackend, TransferDirection};
    use tetituts::engine::api::{EntryOutcomeView, EntryResult};

    const OFFER: OfferArg = HexId([0x22; 16]);
    const PEER: PeerArg = HexId([0x44; 32]);

    fn receipt(dir: &Path) -> AppState {
        let mut s: AppState = crate::testkit::fixture_state();
        s.settings.integrations.drag_native = true;
        s.backends = Some(BackendView {
            named_profile: false,
            desktop: DesktopBackend {
                session: DesktopSession::Windows,
                ble: false,
                wayland: false,
            },
            radio: None,
            caps: tetituts::proto::Caps::empty(),
        });
        s.transfers.truncate(1);
        let t = &mut s.transfers[0];
        t.offer = OFFER.offer_id();
        t.peer = PEER.device_id();
        t.direction = TransferDirection::Receive;
        t.relay = false;
        t.saved_dir = Some(dir.canonicalize().unwrap());
        t.state = TransferState::Done {
            entries: vec![
                EntryResult {
                    entry: "résumé.txt".into(),
                    outcome: EntryOutcomeView::Published {
                        renamed: Some("résumé (2).txt".into()),
                    },
                },
                EntryResult {
                    entry: "folder".into(),
                    outcome: EntryOutcomeView::Published { renamed: None },
                },
                EntryResult {
                    entry: "skipped".into(),
                    outcome: EntryOutcomeView::Skipped,
                },
            ],
        };
        mark_results(&mut s);
        s
    }

    #[test]
    fn copy_uses_only_the_actual_published_name_of_the_receipt() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let s = receipt(&dir);
        for name in ["résumé.txt", "résumé (2).txt", "skipped", "other"] {
            std::fs::write(dir.join(name), b"file").unwrap();
        }
        std::fs::create_dir(dir.join("folder")).unwrap();
        for valid in ["résumé (2).txt", "folder"] {
            assert_eq!(item(&s, OFFER, PEER, valid).unwrap(), dir.join(valid));
        }
        for invalid in [
            "résumé.txt",
            "other",
            "skipped",
            "..",
            "./folder",
            "folder/a",
            "/tmp",
        ] {
            assert!(item(&s, OFFER, PEER, invalid).is_err());
        }
        assert!(item(&s, OFFER, HexId([3; 32]), "folder").is_err());
        assert!(item(&s, HexId([2; 16]), PEER, "folder").is_err());
        std::fs::remove_dir(dir.join("folder")).unwrap();
        assert!(item(&s, OFFER, PEER, "folder").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("other"), dir.join("folder")).unwrap();
            assert!(item(&s, OFFER, PEER, "folder").is_err());
        }
    }

    #[test]
    fn no_drag_for_partial_unauthorized_relay_or_sender_rows() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("folder")).unwrap();
        let original = receipt(tmp.path());
        assert!(original.transfers[0].can_drag);
        for change in 0..6 {
            let mut s = original.clone();
            match change {
                0 => s.settings.integrations.drag_native = false,
                1 => s.backends.as_mut().unwrap().desktop.session = DesktopSession::Headless,
                2 => s.transfers[0].direction = TransferDirection::Send,
                3 => s.transfers[0].relay = true,
                4 => s.transfers[0].state = TransferState::Cancelled,
                _ => s.transfers[0].saved_dir = None,
            }
            mark_results(&mut s);
            assert!(!s.transfers[0].can_drag);
            assert!(item(&s, OFFER, PEER, "folder").is_err());
        }
    }
}
