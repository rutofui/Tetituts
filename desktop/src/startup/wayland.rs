//! Keep the initial portal prompts above the workspace. Both the capture
//! and RemoteDesktop workers can start before the GTK window is mapped.
use gdkwayland::WaylandWindow;
use gtk::{glib, prelude::*};
use platform_linux::wayland::{defer_input_dialogs, set_input_dialog_parent};
use std::{cell::Cell, rc::Rc, time::Duration};
use tauri::{AppHandle, Manager, Runtime};

pub(crate) fn attach_input_dialogs<R: Runtime>(app: &AppHandle<R>) {
    let Some(window) = app.get_webview_window(crate::tray::MAIN_LABEL) else {
        return;
    };
    let Ok(widget) = window.gtk_window() else {
        return;
    };
    let pending = Rc::new(Cell::new(defer_input_dialogs()));
    let exported = Rc::new(Cell::new(false));
    let start = {
        let pending = pending.clone();
        let exported = exported.clone();
        move |widget: &gtk::ApplicationWindow| {
            let native = widget
                .window()
                .and_then(|w| w.downcast::<WaylandWindow>().ok());
            let Some(native) = native else {
                pending.take();
                return;
            };
            let ready = pending.clone();
            let accepted = native.export_handle(move |_, handle| {
                set_input_dialog_parent(Some(handle));
                ready.take();
            });
            exported.set(accepted);
            if !accepted {
                pending.take();
            }
        }
    };
    if widget.is_mapped() {
        start(&widget);
    }
    widget.connect_map(start);
    widget.connect_unmap(move |widget| {
        set_input_dialog_parent(None);
        if exported.replace(false) {
            if let Some(native) = widget
                .window()
                .and_then(|w| w.downcast::<WaylandWindow>().ok())
            {
                native.unexport_handle();
            }
        }
    });
    // The initial show already has a six-second fallback. A missing surface
    // or a compositor that never calls back must not strand either worker.
    glib::timeout_add_local_once(Duration::from_secs(7), move || {
        pending.take();
    });
}
