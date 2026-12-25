//! Perubahan per bidang dari panel. Jeda clipboard punya perintah sendiri.
//! Validasi konflik dan penerapan memakai salinan milik aktor saat memproses
//! perintah, sehingga perubahan dari tray atau pairing tidak hilang.
use super::{codes, Chord, EngineError, Settings, Theme};
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingEdit<T> {
    pub before: T,
    pub after: T,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsPatch {
    pub name: Option<SettingEdit<String>>,
    pub port: Option<SettingEdit<u16>>,
    pub listening: Option<SettingEdit<bool>>,
    pub controller: Option<SettingEdit<bool>>,
    pub receive_dir: Option<SettingEdit<PathBuf>>,
    pub chord: Option<SettingEdit<Chord>>,
    pub auto_accept_files: Option<SettingEdit<bool>>,
    pub diagnostics: Option<SettingEdit<bool>>,
    pub autostart: Option<SettingEdit<bool>>,
    pub shared_pointer: Option<SettingEdit<bool>>,
    pub theme: Option<SettingEdit<Theme>>,
    pub exp_drag_native: Option<SettingEdit<bool>>,
    pub exp_ble: Option<SettingEdit<bool>>,
    pub exp_wayland: Option<SettingEdit<bool>>,
}

fn apply<T: Eq>(value: &mut T, edit: Option<SettingEdit<T>>) -> Result<(), EngineError> {
    if let Some(SettingEdit { before, after }) = edit {
        if *value != before && *value != after {
            return Err(EngineError::new(
                codes::SETTINGS_CONFLICT,
                "A setting you edited has changed elsewhere. Review your edits before saving again.",
            ));
        }
        *value = after;
    }
    Ok(())
}

impl SettingsPatch {
    pub(in crate::engine) fn merge(self, current: &Settings) -> Result<Settings, EngineError> {
        let mut s = current.clone();
        apply(&mut s.name, self.name)?;
        apply(&mut s.port, self.port)?;
        apply(&mut s.listening, self.listening)?;
        apply(&mut s.controller, self.controller)?;
        apply(&mut s.receive_dir, self.receive_dir)?;
        apply(&mut s.chord, self.chord)?;
        apply(&mut s.auto_accept_files, self.auto_accept_files)?;
        apply(&mut s.diagnostics, self.diagnostics)?;
        apply(&mut s.autostart, self.autostart)?;
        apply(&mut s.shared_pointer, self.shared_pointer)?;
        apply(&mut s.theme, self.theme)?;
        apply(&mut s.integrations.drag_native, self.exp_drag_native)?;
        apply(&mut s.integrations.ble, self.exp_ble)?;
        apply(&mut s.integrations.wayland, self.exp_wayland)?;
        Ok(s)
    }
}
