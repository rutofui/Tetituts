//! Perintah pengaturan, transaksi penyimpanan dan penerapan efek samping.

use super::*;

/// Pengaturan efektif saat start: berkas `settings.json` menang; bila belum ada,
/// bawaan aman K-7 dengan nama/port/folder/peran/chord dari `EngineConfig`.
/// Bidang identitas yang kosong di berkas diisi dari `EngineConfig`.
pub(crate) fn effective_settings(persisted: Option<Settings>, cfg: &EngineConfig) -> Settings {
    let mut settings = match persisted {
        None => {
            let mut s =
                Settings::secure_defaults(cfg.name.clone(), cfg.port, cfg.receive_dir.clone());
            s.controller = cfg.controller;
            if cfg.chord.is_valid() {
                s.chord = cfg.chord.clone();
            }
            s
        }
        Some(mut s) => {
            if s.name.trim().is_empty() {
                s.name = cfg.name.clone();
            }
            if s.receive_dir.as_os_str().is_empty() {
                s.receive_dir = cfg.receive_dir.clone();
            }
            // Pintasan lama yang kini tidak sah (mis. Shift + huruf dari versi
            // sebelumnya) diganti bawaan agar tidak memakan ketikan.
            if !s.chord.is_valid() {
                s.chord = crate::ports::Chord::default();
            }
            s.version = api::SETTINGS_VERSION;
            s
        }
    };
    // Old profiles and hostnames can predate the editor's validation. Keep
    // a usable DNS-SD instance and Hello name without changing the saved file.
    settings.name.retain(|c| !invalid_device_name_char(c));
    settings.name = clamp_bytes(settings.name.trim(), MAX_NAME_BYTES)
        .trim_end()
        .to_owned();
    if settings.name.is_empty() {
        settings.name = "Tetituts".into();
    }
    if let Some(desktop) = cfg.desktop {
        if !desktop.session.supports_return_chord(&settings.chord) {
            settings.chord = crate::ports::Chord::default();
        }
        // There is one OS login entry. Only the default desktop profile owns it.
        if !cfg.profile.is_empty() {
            settings.autostart = false;
        }
    }
    settings
}

/// Mode pointer bersama berlaku di host ini. Linux tidak pernah mengiklankan
/// cap-nya (lihat `shared_pointer_cap`), jadi di sana setelan itu tidak
/// menyalakan apa pun di thread kendali.
pub(crate) fn shared_mode(s: &Settings) -> bool {
    s.shared_pointer && !cfg!(target_os = "linux")
}

/// Sumber capture berjalan: pengendali klasik ATAU mode pointer bersama (yang
/// sengaja tidak mensyaratkan `controller`: dua pengendali merusak peran clipboard).
pub(crate) fn source_runs(s: &Settings) -> bool {
    s.controller || shared_mode(s)
}

/// Sumber berjalan HANYA karena pointer bersama: perangkat yang setelan
/// pengendalinya mati hanya boleh menyeberang/fokus ke peer bersama.
pub(crate) fn shared_only(s: &Settings) -> bool {
    shared_mode(s) && !s.controller
}

// Keep the joiners used in natural text and emoji. Reject invisible
// directional overrides, line separators and nonprinting control codes.
pub(super) fn invalid_device_name_char(c: char) -> bool {
    c.is_control()
        || matches!(c,
        '\u{ad}' | '\u{061c}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}' |
        '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}')
}

/// Validasi `Settings` dari UI sebelum dipakai.
pub(crate) fn validate_settings(s: &Settings) -> Result<(), EngineError> {
    if s.name.trim().is_empty() {
        return Err(invalid("The computer name cannot be empty."));
    }
    if s.name.chars().any(invalid_device_name_char) {
        return Err(invalid(
            "Remove control or directional characters from the computer name.",
        ));
    }
    if s.name.len() > MAX_NAME_BYTES {
        return Err(invalid("The computer name is too long."));
    }
    if !s.chord.is_valid() {
        return Err(invalid(
            "The shortcut for returning control here is invalid.",
        ));
    }
    Ok(())
}

impl Engine {
    pub(super) fn cmd_set_listening(&mut self, on: bool) -> Result<Reply, EngineError> {
        if on && self.core.settings.listening {
            return self.cmd_retry_listening(self.core.settings.port);
        }
        let mut s = self.core.settings.clone();
        s.listening = on;
        self.apply_settings(s)?;
        Ok(Reply::Done)
    }

    // The UI can still show a retry from the previous snapshot after another
    // action disabled incoming connections. A retry never edits this choice.
    pub(super) fn cmd_retry_listening(&mut self, port: u16) -> Result<Reply, EngineError> {
        let saved = &self.core.settings;
        if !saved.listening || saved.port != port {
            return Err(engine_err(
                api::codes::SETTINGS_CONFLICT,
                "Incoming connections changed. Check the saved port and settings before retrying.",
            ));
        }
        self.apply_listening()?;
        self.dirty();
        Ok(Reply::Done)
    }

    pub(super) fn cmd_retry_bluetooth(&mut self) -> Result<Reply, EngineError> {
        let saved = &self.core.settings;
        if !saved.listening || !saved.integrations.ble || self.core.net.listening_port().is_none() {
            return Err(engine_err(
                api::codes::SETTINGS_CONFLICT,
                "Check Bluetooth and incoming connections in Settings before retrying.",
            ));
        }
        // A failed port change can leave the previous listener serving users.
        // Retrying Bluetooth must not replace it or try to bind the busy port.
        if self.core.net.ble_view().is_some() {
            self.core.net.start_ble_advert();
        } else {
            self.ensure_ble()?;
        }
        self.dirty();
        Ok(Reply::Done)
    }

    pub(super) fn cmd_set_controller(&mut self, on: bool) -> Result<Reply, EngineError> {
        let mut s = self.core.settings.clone();
        s.controller = on;
        self.apply_settings(s)?;
        Ok(Reply::Done)
    }

    pub(super) fn cmd_update_settings(&mut self, settings: Settings) -> Result<Reply, EngineError> {
        // Snapshot lama tidak dapat membedakan niat melanjutkan dari jeda baru di tray.
        if self.core.settings.clipboard_paused && !settings.clipboard_paused {
            return Err(EngineError::new(
                api::codes::SETTINGS_CONFLICT,
                "Clipboard sharing is paused. Resume it explicitly before replacing settings.",
            ));
        }
        let settings_rev = self.save_settings(settings)?;
        Ok(Reply::Settings { settings_rev })
    }

    pub(super) fn cmd_patch_settings(
        &mut self,
        patch: api::SettingsPatch,
    ) -> Result<Reply, EngineError> {
        let settings = patch.merge(&self.core.settings)?;
        let settings_rev = self.save_settings(settings)?;
        Ok(Reply::SettingsPatched {
            settings_rev,
            settings: self.core.settings.clone(),
        })
    }

    fn save_settings(&mut self, settings: Settings) -> Result<u64, EngineError> {
        let previous = self.core.settings.clone();
        let listener_error = match self.apply_settings(settings) {
            Err(e) if e.code == err::LISTEN => Some(e),
            result => {
                result?;
                None
            }
        };
        if previous != self.core.settings {
            let mut effective = self.core.settings.clone();
            effective.clipboard_paused |= self.core.session_blocks.blocked();
            self.forward_to_hooks(&Cmd::UpdateSettings(effective));
        }
        if let Some(error) = listener_error {
            self.notice(notice::LISTEN_FAILED, error.message);
        }
        // Revisi ditetapkan saat perubahan diterapkan, bukan saat snapshot berikutnya dibangun:
        // UI menahan nilai hasil Simpan sampai snapshot mencapai revisi ini.
        Ok(self.settings_rev())
    }

    /// Revisi pengaturan efektif; naik sekali untuk setiap perubahan `core.settings`.
    pub(super) fn settings_rev(&mut self) -> u64 {
        let (rev, seen) = &mut self.core.settings_rev;
        if seen.as_ref() != Some(&self.core.settings) {
            *rev += 1;
            *seen = Some(self.core.settings.clone());
        }
        *rev
    }

    /// Validasi, simpan, lalu terapkan efek samping perubahan `Settings`. Gagal simpan =
    /// tidak ada perubahan. Galat pengikatan pendengar dikembalikan SETELAH pengaturan tersimpan.
    pub(super) fn apply_settings(&mut self, new: Settings) -> Result<(), EngineError> {
        validate_settings(&new)?;
        if let Some(desktop) = self.core.cfg.desktop {
            if !desktop.session.supports_return_chord(&new.chord) {
                return Err(invalid(
                    "Choose a return shortcut supported by this desktop session.",
                ));
            }
            if new.autostart && !self.core.cfg.profile.is_empty() {
                return Err(invalid(
                    "Manage launch at sign-in from the default profile.",
                ));
            }
        }
        let mut new = new;
        new.version = api::SETTINGS_VERSION;
        if new == self.core.settings {
            return Ok(());
        }
        self.core
            .store
            .save_settings(&new)
            .map_err(|e| storage_err(&e))?;
        self.apply_committed_settings(new)
    }

    pub(super) fn apply_committed_settings(&mut self, new: Settings) -> Result<(), EngineError> {
        let old = std::mem::replace(&mut self.core.settings, new.clone());
        self.core.cfg.diagnostics.configure(&new);
        if new.name != old.name {
            self.core.pairing.set_name(new.name.clone());
            self.core.net.set_advert_name(new.name.clone());
        }
        let mut result = Ok(());
        // A radio change is independent of TCP. Stop before rebinding a port
        // so a disabled radio cannot start advertising in the meantime.
        let radio_change = new.integrations.ble != old.integrations.ble;
        if radio_change && !new.integrations.ble {
            self.core.net.detach_ble();
        }
        if new.listening != old.listening || new.port != old.port {
            result = self.apply_listening();
        }
        if radio_change && new.integrations.ble && self.core.cfg.ble_factory.is_some() {
            // The user's choice is already saved. A disconnected adapter must
            // neither roll back unrelated settings nor stop the TCP listener.
            if let Err(error) = self.ensure_ble() {
                self.notice("ble", error.message);
            }
        }
        if shared_mode(&new) != shared_mode(&old) {
            self.ctl_cmd(CtlCmd::SetShared(shared_mode(&new)));
            if !shared_mode(&new) {
                // Dimatikan: lepas segera (keyakinan sudah mati, jadi ini bukan
                // klaim); perubahan caps menyambung ulang sesi.
                self.ctl_cmd(CtlCmd::ReturnLocal);
            }
        }
        if shared_only(&new) != shared_only(&old) {
            self.ctl_cmd(CtlCmd::SharedOnly(shared_only(&new)));
        }
        if source_runs(&new) != source_runs(&old) {
            self.core.capture = source_runs(&new).then_some(api::CaptureStatus::Starting);
            self.ctl_cmd(CtlCmd::SetController(source_runs(&new)));
            if source_runs(&new) {
                self.push_layout();
            }
        }
        if old.controller && !new.controller {
            self.core.pairing.keep_controller_off();
            self.refresh_target_roster();
        }
        if old.controller != new.controller || shared_mode(&new) != shared_mode(&old) {
            // The controller role and shared pointer capability are negotiated in Hello. Retire stale sessions
            // before a new focus can succeed and then drop at the next OS poll.
            self.refresh_advertised_caps();
        }
        // Roster tujuan memuat nama hub dan label folder terima hub (`sync_rosters`); ia
        // hanya mengirim bila daftar berubah, jadi menandai kotor tiap perubahan itu murah.
        self.core.peers_dirty = true;
        if new.chord != old.chord {
            self.ctl_cmd(CtlCmd::SetChord(new.chord.clone()));
        }
        self.dirty();
        result
    }

    /// Retry a missing adapter only on opt-in or an explicit search. Native
    /// permission prompts belong to the transport worker, never to polling.
    pub(super) fn ensure_ble(&mut self) -> Result<(), EngineError> {
        if self.core.net.ble_view().is_some() {
            return Ok(());
        }
        let Some(make) = self
            .core
            .cfg
            .ble_factory
            .filter(|_| self.core.settings.integrations.ble)
        else {
            return Err(EngineError::not_available());
        };
        let unavailable = EngineError::bluetooth_unavailable;
        self.core.net.attach_ble(make().map_err(|_| unavailable())?);
        self.core.net.ble_view().map(|_| ()).ok_or_else(unavailable)
    }

    fn apply_listening(&mut self) -> Result<(), EngineError> {
        let (on, port) = (self.core.settings.listening, self.core.settings.port);
        if !on {
            let _ = self.core.net.set_listening(false, port);
            let now = self.now();
            let outs = self.core.pairing.close(now);
            self.apply_pairing(outs);
            self.core.gate.close();
            return Ok(());
        }
        match self.core.net.set_listening(true, port) {
            Ok(_) => Ok(()),
            Err(e) => Err(engine_err(
                err::LISTEN,
                format!(
                    "Could not listen on port {port} ({:?}). Free the port and retry the listener, or choose another port in Settings.",
                    e.kind(),
                ),
            )),
        }
    }
}
