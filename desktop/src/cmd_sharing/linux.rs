//! Select a received item without launching it. ShowItems also works when
//! the item is a directory. Never fall back to opening an untrusted path.
//! https://wiki.freedesktop.org/Specifications/file-manager-interface/
use super::{EngineError, Path, REVEAL_FAILED};
use gtk::{gio, gio::prelude::FileExt, glib, glib::variant::ToVariant};

const MANAGER: &str = "org.freedesktop.FileManager1";
const OBJECT: &str = "/org/freedesktop/FileManager1";

fn parameters(target: &Path) -> Result<glib::Variant, EngineError> {
    if !target.is_absolute() || target.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(EngineError::new(
            REVEAL_FAILED,
            "This file’s location is invalid.",
        ));
    }
    // GFile encodes path bytes (including non-UTF-8 bytes) as a local file URI.
    // Keep the file name out of the shell, IPC result and diagnostics.
    let uri = gio::File::for_path(target).uri();
    Ok((vec![uri.as_str()], "").to_variant())
}

pub(super) fn reveal(target: &Path) -> Result<(), EngineError> {
    let args = parameters(target)?;
    let unavailable = |_| {
        EngineError::new(
            REVEAL_FAILED,
            "The file manager could not show this item. Open the folder where you received it. \
             Check your current destination in Settings → General.",
        )
    };
    let session =
        gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).map_err(unavailable)?;
    session
        .call_sync(
            Some(MANAGER),
            OBJECT,
            MANAGER,
            "ShowItems",
            Some(&args),
            Some(glib::VariantTy::UNIT),
            gio::DBusCallFlags::NONE,
            5_000,
            gio::Cancellable::NONE,
        )
        .map(|_| ())
        .map_err(unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    #[test]
    fn select_one_local_uri_with_the_original_path_bytes() {
        let target = Path::new(OsStr::from_bytes(b"/tmp/a\xff/b #?% \xe6\x96\x87.desktop"));
        let args = parameters(target).unwrap();
        assert_eq!(args.type_().as_str(), "(ass)");
        let (items, startup) = args.get::<(Vec<String>, String)>().unwrap();
        assert_eq!(
            items,
            ["file:///tmp/a%FF/b%20%23%3F%25%20%E6%96%87.desktop"]
        );
        assert!(startup.is_empty());
    }

    #[test]
    fn never_interpret_a_name_as_an_address() {
        for name in [
            "",
            "file:///etc",
            "https://example.test",
            "../item",
            "/bad\0name",
        ] {
            assert!(parameters(Path::new(name)).is_err(), "{name:?}");
        }
    }
}
