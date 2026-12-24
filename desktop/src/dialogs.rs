//! Keep a single chooser attached to the window. A cancelled picker grants no access.
use crate::ipc::invalid;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri_plugin_dialog::FilePath;
use tetituts::engine::api::EngineError;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pick {
    Files,
    Folder,
    Destination,
}

impl Pick {
    fn title(self) -> &'static str {
        match self {
            Self::Files => "Choose files to send",
            Self::Folder => "Choose a folder to send",
            Self::Destination => "Choose where to save received files",
        }
    }
}

struct Open<'a>(&'a AtomicBool);

impl<'a> Open<'a> {
    fn begin(flag: &'a AtomicBool) -> Result<Self, EngineError> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| invalid("Finish the open file or folder dialog first."))?;
        Ok(Self(flag))
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub(crate) async fn choose<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    kind: Pick,
) -> Result<Vec<FilePath>, EngineError> {
    static OPEN: AtomicBool = AtomicBool::new(false);
    let open = Open::begin(&OPEN)?;
    let failed = || invalid("Could not open the file or folder dialog. Try again.");
    let (tx, mut rx) = tauri::async_runtime::channel(1);
    let finish = move |selected| {
        drop(open);
        let _ = tx.try_send(selected);
    };

    #[cfg(not(target_os = "linux"))]
    {
        use tauri_plugin_dialog::DialogExt;
        let picker = window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title(kind.title());
        if kind == Pick::Files {
            picker.pick_files(move |files| finish(files.unwrap_or_default()));
        } else {
            picker.pick_folder(move |folder| finish(folder.into_iter().collect()));
        }
    }
    #[cfg(target_os = "linux")]
    {
        // GTK is already running on Tauri's main thread. FileChooserNative honors
        // the desktop's portal settings and also works on a plain X11 session
        // with neither a portal service nor a separate zenity executable.
        use gtk::prelude::*;
        let source = window.clone();
        window
            .run_on_main_thread(move || {
                let Ok(parent) = source.gtk_window() else {
                    return;
                };
                let action = if kind == Pick::Files {
                    gtk::FileChooserAction::Open
                } else {
                    gtk::FileChooserAction::SelectFolder
                };
                let picker = gtk::FileChooserNative::new(
                    Some(kind.title()),
                    Some(&parent),
                    action,
                    Some("_Select"),
                    Some("_Cancel"),
                );
                picker.set_modal(true);
                picker.set_local_only(true);
                picker.set_select_multiple(kind == Pick::Files);
                picker.set_create_folders(kind == Pick::Destination);
                gtk::glib::MainContext::default().spawn_local(async move {
                    let accepted = picker.run_future().await == gtk::ResponseType::Accept;
                    let selected = if accepted {
                        picker.filenames().into_iter().map(FilePath::from).collect()
                    } else {
                        Vec::new()
                    };
                    picker.destroy();
                    finish(selected);
                });
            })
            .map_err(|_| failed())?;
    }
    rx.recv().await.ok_or_else(failed)
}

#[cfg(target_os = "linux")]
pub(crate) fn startup_error(app: &tauri::AppHandle, message: &str) {
    use gtk::prelude::*;
    // The main window is hidden on startup failures. Keep the recovery message
    // visible even on desktops without a notification or portal service.
    let dialog = gtk::MessageDialog::new(
        None::<&gtk::Window>,
        gtk::DialogFlags::MODAL,
        gtk::MessageType::Error,
        gtk::ButtonsType::Close,
        message,
    );
    dialog.set_title("Tetituts");
    let handle = app.clone();
    dialog.connect_response(move |dialog, _| {
        dialog.hide();
        handle.exit(1);
    });
    dialog.show_all();
    dialog.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_picker_waits_only_until_the_first_closes() {
        let flag = AtomicBool::new(false);
        let first = Open::begin(&flag).unwrap();
        assert!(Open::begin(&flag).is_err());
        drop(first);
        assert!(Open::begin(&flag).is_ok());
        assert!(!flag.load(Ordering::Acquire));
    }
}
