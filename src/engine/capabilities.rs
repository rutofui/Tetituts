//! Pantau port OS dan perbarui kemampuan yang diumumkan kepada peer.

use super::*;

/// `InputSink` dapat dipakai sebagai tujuan kendali.
pub(crate) fn sink_usable(c: SinkCaps) -> bool {
    c.keyboard || c.buttons || c.pointer_absolute || c.scroll
}

/// `Hello.caps` kita. `sharing` = kait berbagi sungguhan terpasang dan folder terima ada.
pub(crate) fn compute_caps(
    sink: SinkCaps,
    source: SourceCaps,
    clip: ClipCaps,
    sharing: bool,
) -> Caps {
    let mut caps = Caps::empty();
    if sink_usable(sink) {
        caps |= Caps::CONTROL_TARGET;
        if sink.pointer_absolute {
            caps |= Caps::POINTER_ABSOLUTE | Caps::BROADCAST_TARGET;
        }
    }
    if source.pointer_observe || source.barriers {
        caps |= Caps::CONTROL_SOURCE;
    }
    if clip.text {
        caps |= Caps::CLIP_TEXT;
    }
    if clip.files {
        caps |= Caps::CLIP_FILES;
    }
    if sharing {
        caps |=
            Caps::FILE_RECEIVE | Caps::FILE_SEND | Caps::CLIP_PREPARE_PROGRESS | Caps::CLIP_MESH;
    }
    if sink_usable(sink) || source.pointer_observe || source.barriers {
        caps |= Caps::LAYOUT_SYNC;
    }
    caps
}

/// `Caps::SHARED_POINTER` diiklankan: pengaturan hidup, sumber dapat mengamati
/// pointer, sink dapat menempatkan pointer secara absolut.
// ponytail: Linux dikecualikan dulu. Pengikut X11 menahan grab root tanpa batas
// (mematikan pengunci layar); Wayland tak bisa grab sesuai permintaan. Jalur
// naik: ScreenSaverNotify -> Locked.
pub(crate) fn shared_pointer_cap(on: bool, sink: SinkCaps, source: SourceCaps) -> bool {
    on && source.pointer_observe && sink.pointer_absolute && !cfg!(target_os = "linux")
}

pub(super) fn local_os() -> Os {
    if cfg!(target_os = "macos") {
        Os::Macos
    } else if cfg!(target_os = "windows") {
        Os::Windows
    } else {
        Os::Linux
    }
}

impl Engine {
    pub(super) fn local_caps(&self) -> Caps {
        let c = &self.core;
        let (sink, source) = (c.ctl.sink_caps(), c.ctl.source_caps());
        let mut caps = Caps::PEER_METADATA
            | Caps::LIVE_AVAILABILITY
            | Caps::TRANSFER_ERRORS
            | Caps::TRANSFER_CHECKPOINTS
            | Caps::TRANSFER_PREPARATION
            | compute_caps(
                sink,
                source,
                c.clipboard.caps(),
                c.sharing && !c.settings.receive_dir.as_os_str().is_empty(),
            );
        if c.net.multi_route() {
            caps |= Caps::MULTI_ROUTE;
            if c.net
                .ble_view()
                .is_some_and(|ble| ble.advertising == api::BleStatus::Active)
            {
                caps |= Caps::BLE_STANDBY;
            }
        }
        if c.cfg.folder_drag.is_some() && c.sharing {
            caps |= Caps::FOLDER_DRAG;
        }
        // A holder must be able to see real motion to return the pointer.
        // Never suppress input on a follower for a stopped or starting source.
        if c.capture == Some(api::CaptureStatus::Running)
            && shared_pointer_cap(c.settings.shared_pointer, sink, source)
        {
            caps |= Caps::SHARED_POINTER;
        }
        caps
    }

    /// Peer ikut mode pointer bersama: setelan sendiri masih hidup, cap
    /// ternegosiasi di sesi INI (yang kita kirim dan yang ia kirim) serta izin
    /// kendali dua arah.
    pub(super) fn is_shared_peer(&self, peer: DeviceId) -> bool {
        if !shared_mode(&self.core.settings) {
            return false;
        }
        let Some(e) = self.core.peers.get(&peer) else {
            return false;
        };
        let (Some(live), Some(h)) = (e.live.as_ref(), e.last_hello.as_ref()) else {
            return false;
        };
        (live.sent_caps & h.caps).contains(Caps::SHARED_POINTER)
            && h.perms.control
            && self.core.trust.get(&peer).is_some_and(|t| t.perms.control)
    }

    /// `Hello` kita untuk `peer`; `caps()` clipboard dibaca ULANG tiap sesi (K30-43).
    pub(super) fn hello_info(&self, peer: DeviceId) -> HelloInfo {
        let c = &self.core;
        let perms = c.trust.get(&peer).map(|t| t.perms).unwrap_or_default();
        let label = c
            .settings
            .receive_dir
            .file_name()
            .map(|n| clamp_bytes(&n.to_string_lossy(), MAX_LABEL_BYTES))
            .unwrap_or_default();
        HelloInfo {
            name: clamp_bytes(&c.settings.name, MAX_NAME_BYTES),
            os: c.os,
            caps: self.local_caps(),
            controller: c.settings.controller,
            monitors: c.local_monitors.clone(),
            perms,
            receive_label: label,
        }
    }

    /// `Locked/WillSleep` -> `TgtCmd::End(Locked/Sleep)`; unblock only once both clear.
    /// `MonitorsChanged` -> baca ulang monitor, `TgtCmd::MonitorsChanged`, `CtlCmd::LayoutApplied`,
    /// kirim `Message::MonitorsChanged` ke semua sesi `exposed`.
    pub(super) fn handle_os(&mut self, ev: OsEvent) {
        match ev {
            OsEvent::Session(event) => {
                let before = self.core.session_blocks.blocked();
                self.core.session_blocks.update(event);
                let blocked = self.core.session_blocks.blocked();
                if blocked {
                    self.core.cancel_previews(None);
                    self.core.drags = Default::default();
                }
                if before != blocked {
                    self.dirty();
                    self.ctl_cmd(CtlCmd::SetLocked(blocked));
                    // The temporary pause belongs to this desktop session.
                    // Never persist it or undo the user's pause on wake.
                    self.forward_to_hooks(&Cmd::ClipboardPause(
                        blocked || self.core.settings.clipboard_paused,
                    ));
                    if blocked {
                        let why = if event == SessionEvent::Locked {
                            EndReason::Locked
                        } else {
                            EndReason::Sleep
                        };
                        self.tgt_cmd(TgtCmd::End { why });
                    }
                }
            }
            OsEvent::MonitorsChanged if self.lifecycle.fenced() => self.lifecycle.defer_monitors(),
            OsEvent::MonitorsChanged => {
                let Ok(mut list) = self.core.monitors.monitors() else {
                    return;
                };
                list.truncate(MAX_MONITORS);
                clamp_monitor_ids(&mut list);
                if list == self.core.local_monitors {
                    return;
                }
                self.core.cancel_previews(None);
                self.core.local_monitors = list.clone();
                self.tgt_cmd(TgtCmd::MonitorsChanged(list.clone()));
                for e in self.core.peers.values() {
                    if let Some(live) = e.live.as_ref().filter(|l| l.exposed) {
                        let _ = live.mux.send_msg(Message::MonitorsChanged {
                            monitors: list.clone(),
                        });
                    }
                }
                if !self.reconcile_layout(true) {
                    self.push_layout();
                }
            }
        }
        self.dirty();
    }

    /// Polling izin OS dan pemeriksaan `caps()` (K30-43).
    pub(super) fn poll_os(&mut self, now: Instant) {
        if self
            .core
            .last_os_poll
            .is_some_and(|t| now < t + OS_PERM_POLL)
        {
            return;
        }
        let first_poll = self.core.last_os_poll.replace(now).is_none();
        for live in self
            .core
            .peers
            .values_mut()
            .filter_map(|p| p.live.as_mut())
            .filter(|s| s.exposed)
        {
            let sample = live.mux.rtt_ms();
            if sample != live.rtt_ms {
                live.rtt_ms = sample;
                self.core.snapshot.mark();
            }
        }
        self.core.ctl.poll_caps();
        if self.core.net.background_lan() {
            let was_interrupted = self.core.net.discovery_view().lan_interrupted;
            if self.core.net.browse_lan(true).is_ok() && first_poll {
                self.core.lan_startup_until = Some(now + Duration::from_millis(1500));
            }
            if was_interrupted != self.core.net.discovery_view().lan_interrupted {
                self.dirty();
            }
        }
        let st = self.core.permissions.status();
        if st != self.core.os_status {
            self.core
                .cfg
                .diagnostics
                .record(Diagnostic::Permissions(st));
            let previous = self.core.os_status;
            self.core.os_status = st;
            self.dirty();
            // Reopening a dismissed consent prompt requires a user action.
            // Only a new, explicit OS grant can resume capture by itself.
            if self.core.capture == Some(api::CaptureStatus::PermissionDenied)
                && previous.listen_events != PermState::Granted
                && st.listen_events == PermState::Granted
            {
                let _ = self.retry_capture();
            }
        }
        self.refresh_advertised_caps();
    }

    /// Update without interrupting control, transfers or clipboard sessions.
    pub(super) fn sync_metadata(&mut self) {
        let info = self.hello_info(self.core.id);
        let metadata = (info.name, info.receive_label);
        for e in self.core.peers.values_mut() {
            let Some(live) = e.live.as_mut().filter(|l| l.exposed) else {
                continue;
            };
            if live.sent_metadata == metadata
                || !e
                    .last_hello
                    .as_ref()
                    .is_some_and(|h| (live.sent_caps & h.caps).contains(Caps::PEER_METADATA))
            {
                continue;
            }
            if live
                .mux
                .send_msg(Message::PeerMetadata {
                    name: metadata.0.clone(),
                    receive_label: metadata.1.clone(),
                })
                .is_ok()
            {
                live.sent_metadata.clone_from(&metadata);
            } else {
                self.core.peers_dirty = true;
            }
        }
    }

    pub(super) fn refresh_advertised_caps(&mut self) {
        // Beri tahu lawan bila kemampuan atau peran lokal berubah sejak `Hello`.
        let caps = self.local_caps();
        if self.core.last_local_caps.replace(caps) != Some(caps) {
            self.dirty();
        }
        let stale: Vec<DeviceId> =
            self.core
                .peers
                .iter_mut()
                .filter_map(|(&id, e)| {
                    let live = e.live.as_mut().filter(|l| l.exposed)?;
                    if live.sent_controller != self.core.settings.controller {
                        return Some(id);
                    }
                    // BLE pacing belongs to this connection's Hello, independent
                    // of the local OS permissions sampled by local_caps().
                    let mut caps = caps | (live.sent_caps & Caps::BLE_CREDIT_PACING);
                    let supports_standby = e
                        .last_hello
                        .as_ref()
                        .is_some_and(|h| h.caps.contains(Caps::MULTI_ROUTE));
                    if !supports_standby {
                        // Legacy availability masks do not include radio status.
                        caps.set(
                            Caps::BLE_STANDBY,
                            live.sent_caps.contains(Caps::BLE_STANDBY),
                        );
                    }
                    if live.sent_caps == caps {
                        return None;
                    }
                    // Keep transfers and unrelated leases alive when an OS grant
                    // changes. Legacy peers, role changes and a full queue still
                    // need a fresh Hello, so a stale snapshot cannot persist.
                    let update = caps & Caps::LIVE_FIELDS;
                    let wire = if supports_standby {
                        update
                    } else {
                        update - Caps::BLE_STANDBY
                    };
                    if e.last_hello.as_ref().is_some_and(|h| {
                        live.sent_caps.with_availability(h.caps, update) == Some(caps)
                    }) && live
                        .mux
                        .send_msg(Message::AvailabilityChanged { caps: wire })
                        .is_ok()
                    {
                        live.sent_caps = caps;
                        return None;
                    }
                    // Disabling shared pointer releases followers immediately. Defer
                    // this one Hello refresh until the classic controller lets go,
                    // so reconnecting does not drop its lease or release held keys.
                    let keep_control = !self.core.settings.shared_pointer
                        && live.sent_caps == (caps | Caps::SHARED_POINTER)
                        && self.core.incoming == Some((id, live.gen, LeasePurpose::Focus));
                    (!keep_control).then_some(id)
                })
                .collect();
        for id in stale {
            self.end_session(id, None, CloseWhy::Local);
            if let Some(e) = self.core.peers.get_mut(&id) {
                e.dial.backoff.reset();
            }
        }
    }

    /// Hold or release the activity guard to match the open sessions.
    pub(super) fn update_power_guard(&mut self) {
        let want = self.core.peers.values().any(|e| e.live.is_some())
            || self.core.incoming.is_some()
            || !self.core.shared_incoming.is_empty()
            || !self.core.outgoing.is_empty();
        match (want, self.core.power_guard.is_some()) {
            (true, false) => {
                self.core.power_guard =
                    Some(self.core.power.hold_active("Active Tetituts session"));
            }
            (false, true) => self.core.power_guard = None,
            _ => {}
        }
    }

    /// Block idle sleep only while another computer uses this one or the reverse.
    pub(super) fn update_awake_guard(&mut self, now: Instant) {
        let c = &mut self.core;
        let mut connected = false;
        for live in c.peers.values().filter_map(|e| e.live.as_ref()) {
            connected = true;
            if live.mux.take_input_seen() {
                c.input_at = Some(now);
            }
        }
        let idle = c.input_at.map(|at| now.saturating_duration_since(at));
        let transfers = c.share.iter().flat_map(|(transfers, _)| transfers);
        let want = connected && in_use(idle, transfers.map(|t| &t.state));
        match (want, c.awake_guard.is_some()) {
            (true, false) => {
                c.awake_guard = Some(c.power.hold_awake("Remote control or file transfer"));
            }
            (false, true) => c.awake_guard = None,
            _ => {}
        }
    }
}

/// Whether idle sleep would interrupt someone. `idle` is the time since the last
/// remote input. Offers, conflicts and suspended transfers wait for a person or a
/// connection and continue after sleep, so they do not count.
pub(super) fn in_use<'a>(
    idle: Option<Duration>,
    mut transfers: impl Iterator<Item = &'a api::TransferState>,
) -> bool {
    use api::TransferState::{Accepted, Preparing, Running, Verified};
    idle.is_some_and(|d| d < AWAKE_AFTER_INPUT)
        || transfers.any(|t| matches!(t, Preparing | Accepted | Running | Verified))
}
