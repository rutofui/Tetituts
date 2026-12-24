//! Local policy shared by the native drag source and the engine's final check.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FileOptions {
    pub edge_send: bool,
    /// Explicitly opt in to starting a transfer before release on Windows.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub on_contact: bool,
    pub cross_screen: bool,
    pub allow_drop: bool,
    pub accept_direct: bool,
}

impl FileOptions {
    // File permissions can be revoked by an edit or a repeat pairing. Do
    // not revive an earlier opt-in when a direction is later enabled again.
    pub(crate) fn for_permissions(mut self, perms: Perms) -> Self {
        self.edge_send &= perms.files_send;
        self.on_contact &= self.edge_send;
        self.cross_screen &= perms.files_send;
        self.allow_drop &= perms.files_receive;
        self.accept_direct &= perms.files_receive;
        self
    }

    pub(super) fn disabled(&self) -> bool {
        !self.edge_send && !self.cross_screen && !self.allow_drop && !self.accept_direct
    }
}

/// A directed edge, bound to the exact direct connection on which it was seen.
/// start/end are logical offsets on the source monitor, half-open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEdge {
    pub source: MonitorInfo,
    pub side: SideName,
    pub start: u32,
    pub end: u32,
    pub peer: DeviceId,
    pub name: String,
    pub receive_label: String,
    pub on_contact: bool,
    pub cross_screen: bool,
    pub target_monitor: String,
    pub target_size: (u32, u32),
    pub target_offset: i64,
    pub session: u64,
    layout: Option<LayoutSyncMeta>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragNotice {
    pub peer: DeviceId,
    pub session: u64,
    pub offer: OfferId,
    pub event: crate::proto::FolderGesture,
}

impl FileEdge {
    pub fn new_gesture(&self) -> io::Result<OfferId> {
        let mut id = [0u8; 16];
        getrandom::fill(&mut id).map_err(|_| io::Error::other("Cannot start file drag"))?;
        Ok(id)
    }
}

impl AppState {
    pub fn file_edges(&self) -> Vec<FileEdge> {
        if self.focus.mode != FocusMode::Local || self.pointer_on.is_some_and(|id| id != self.me.id)
        {
            return vec![];
        }
        self.bound_file_edges()
    }

    // After button-up the regular pointer may already have crossed. Still
    // require the identical route, local session and directional permissions.
    pub(crate) fn bound_file_edges(&self) -> Vec<FileEdge> {
        if self.session_blocked
            || self.controlled_by.is_some()
            || !self
                .peers
                .iter()
                .any(|p| p.options.files.edge_send || p.options.files.cross_screen)
        {
            return vec![];
        }
        let Some(local) = self
            .layout
            .doc
            .devices
            .iter()
            .find(|d| d.device == DeviceRef::SelfDevice)
        else {
            return vec![];
        };
        let Some(detected) = self
            .layout
            .detected
            .iter()
            .find(|d| d.device == DeviceRef::SelfDevice)
        else {
            return vec![];
        };
        self.layout
            .routes
            .iter()
            .filter_map(|route| {
                let (DeviceRef::SelfDevice, DeviceRef::Peer(peer)) = (route.from.0, route.to.0)
                else {
                    return None;
                };
                let p = self.peers.iter().find(|p| p.id == peer)?;
                let cross_screen = p.options.files.cross_screen;
                if (!p.options.files.edge_send && !cross_screen)
                    || (cross_screen && !p.caps.contains(Caps::FOLDER_DRAG))
                    || !p.online
                    || p.pending_pair
                    || !p.my_perms.files_send
                    || !p.their_perms.files_receive
                    || !p.caps.contains(Caps::FILE_RECEIVE)
                {
                    return None;
                }
                let saved = local.monitors.iter().find(|m| m.id == route.from.1)?;
                let source = detected.monitors.iter().find(|m| m.id == saved.id)?;
                let (base, len) = match route.side {
                    SideName::Left | SideName::Right => {
                        (i64::from(local.y) + i64::from(saved.y), source.h)
                    }
                    SideName::Top | SideName::Bottom => {
                        (i64::from(local.x) + i64::from(saved.x), source.w)
                    }
                };
                let start = u32::try_from(route.start.checked_sub(base)?).ok()?;
                let end = u32::try_from(route.end.checked_sub(base)?).ok()?;
                if start >= end || end > len {
                    return None;
                }
                let target = p.monitors.iter().find(|m| m.id == route.to.1)?;
                let device = self
                    .layout
                    .doc
                    .devices
                    .iter()
                    .find(|d| d.device == route.to.0)?;
                let placed = device.monitors.iter().find(|m| m.id == target.id)?;
                let offset = match route.side {
                    SideName::Left | SideName::Right => i64::from(device.y) + i64::from(placed.y),
                    SideName::Top | SideName::Bottom => i64::from(device.x) + i64::from(placed.x),
                };
                Some(FileEdge {
                    on_contact: p.options.files.on_contact,
                    cross_screen,
                    target_size: (target.w, target.h),
                    target_offset: route.start - offset,
                    source: source.clone(),
                    side: route.side,
                    start,
                    end,
                    peer,
                    name: p.name.clone(),
                    receive_label: p.receive_label.clone(),
                    target_monitor: route.to.1.clone(),
                    session: p.edge_session?,
                    layout: self.layout.doc.sync.clone(),
                })
            })
            .collect()
    }
}
