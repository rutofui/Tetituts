//! Version 2 control messages, K-1 wire tags and shared routing, lease and focus
//! types. This module works without the `net` feature.
//!
//! Control frames use `[u32 big-endian length][u8 tag][body]` with a 64 KiB
//! limit. Tags 1–5 carry lease frames (`control_session`), 6 carries a `Msg`
//! (one postcard-encoded [`Message`] up to 16 KiB), and 7 carries a `Part`
//! of a larger logical message.
//!
//! Changes to public field names and types require the contract change process.
//! The decoder checks the `MAX_*` limits before allocation as required by K-2.
//!
//! K-1 defines separate number spaces for [`FrameTag`] (1–7) and [`InputKind`]
//! (0–6). Frozen types also include `RouteClass`, `RouteKind`, `Limits`,
//! `LeaseTiming` and `LEASE_*_DEFAULT` for the WS-16 `RouteBook`, plus
//! `FocusView` and `FocusTarget` for the WS-13 `Router`. The original names
//! remain available through `engine::api`.
//!
//! The `#[serde(with = ...)]` helpers in `crate::layout_doc::hexid`
//! (`id32`, `id32_opt`, `id32_vec`, `id32_set`, `id32_map`) retain their
//! frozen K-5/K-6 location.

use serde::{Deserialize, Serialize};
use std::io;
use std::time::Duration;

// ---------------------------------------------------------------- constants

pub const PROTO_VERSION: u16 = 2;
pub const ALPN_CONTROL: &[u8] = b"tetituts/control/2";
/// A trusted spare control link. It cannot start a session until selected.
pub const ALPN_STANDBY: &[u8] = b"tetituts/standby/1";
pub const ALPN_DATA: &[u8] = b"tetituts/data/1";
pub const ALPN_PAIR: &[u8] = b"tetituts/pair/1";
/// Pairing with a permission proposal during code comparison.
pub const ALPN_PAIR_V2: &[u8] = b"tetituts/pair/2";
/// Logical message reassembled from `Part` frames.
pub const MAX_MSG_BYTES: usize = 2 * 1024 * 1024;
/// Fast route `Part` chunk size. Slow routes use [`MAX_PART_BYTES_SLOW`].
pub const MAX_PART_BYTES: usize = 16 * 1024;
pub const MAX_PART_BYTES_SLOW: usize = 2 * 1024;
/// One `Message` in a tag 6 frame.
pub const MAX_INLINE_MSG_BYTES: usize = 16 * 1024;
/// Pre-authentication pairing message for both ALPN versions.
pub const MAX_PAIR_MSG_BYTES: usize = 512;
/// Control connection frame (`src/transport.rs`).
pub const MAX_FRAME_BYTES: usize = 64 * 1024;
/// Concurrent `Part` streams per connection.
pub const MAX_PART_STREAMS: usize = 4;

// Field limits count UTF-8 bytes for strings and elements for collections.
pub const MAX_NAME_BYTES: usize = 63;
pub const MAX_LABEL_BYTES: usize = 63;
pub const MAX_MONITOR_ID_BYTES: usize = 64;
pub const MAX_MONITORS: usize = 32;
pub const MAX_ROSTER: usize = 64;
pub const MAX_LAYOUT_DEVICES: usize = MAX_ROSTER;
pub const MAX_LAYOUT_UNPLACED_MONITORS: usize = MAX_LAYOUT_DEVICES * MAX_MONITORS;
pub const MAX_IDENTIFY_LABELS: usize = MAX_MONITORS;
/// Clipboard text limit, matching `clipboard::MAX_TEXT_BYTES`.
pub const MAX_CLIP_TEXT_BYTES: usize = 1024 * 1024;
/// Offer or transfer result entries, matching `transfer_manifest::MAX_ENTRIES`.
pub const MAX_TRANSFER_ENTRIES: usize = 10_000;
/// Relative entry path, matching `transfer_manifest::MAX_PATH_BYTES`.
pub const MAX_ENTRY_PATH_BYTES: usize = 4_096;
/// New entry name, matching `transfer_manifest::MAX_COMPONENT_BYTES`.
pub const MAX_RENAMED_BYTES: usize = 255;

// ---------------------------------------------------------------- identity

/// SHA-256 digest of the device certificate.
pub type DeviceId = [u8; 32];
pub type OfferId = [u8; 16];

// ---------------------------------------------------------------- capabilities

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
    pub struct Caps: u32 {
        const CONTROL_TARGET   = 1 << 0;
        const CONTROL_SOURCE   = 1 << 1;
        const POINTER_ABSOLUTE = 1 << 2;
        const CLIP_TEXT        = 1 << 3;
        const CLIP_FILES       = 1 << 4;
        const FILE_RECEIVE     = 1 << 5;
        const FILE_SEND        = 1 << 6;
        const BROADCAST_TARGET = 1 << 7;
        const DRAG_SOURCE      = 1 << 8;
        const DRAG_TARGET      = 1 << 9;
        const LAYOUT_SYNC      = 1 << 10;
        const CLIP_PREPARE_PROGRESS = 1 << 11;
        /// Shared pointer mode with one cursor visible across devices.
        const SHARED_POINTER   = 1 << 12;
        /// Hubless clipboard accepts text announcements and explicit sends from any authorized
        /// peer, including peers outside the controller role.
        const CLIP_MESH        = 1 << 13;
        const PEER_METADATA    = 1 << 14;
        /// Application-rendered file cursor over an open destination folder.
        const FOLDER_DRAG      = 1 << 15;
        /// Both peers may report OS input/clipboard availability during this session.
        const LIVE_AVAILABILITY = 1 << 16;
        /// TransferCancel can distinguish a changed source from a full destination.
        const TRANSFER_ERRORS = 1 << 17;
        /// Bound the number of completed files in flight on a data connection.
        const TRANSFER_CHECKPOINTS = 1 << 18;
        /// Receiver can acknowledge an offer before preparing destination files.
        const TRANSFER_PREPARATION = 1 << 19;
        /// BLE peers return stream credits early to bound radio queueing.
        const BLE_CREDIT_PACING = 1 << 20;
        /// Can keep other authenticated transports ready while one carries input.
        const MULTI_ROUTE = 1 << 21;
        /// A Bluetooth listener is available for an automatic standby link.
        const BLE_STANDBY = 1 << 22;
    }
}

#[cfg(any(feature = "net", test))]
impl Caps {
    /// Complete snapshot carried by AvailabilityChanged. Protocol extensions,
    /// file transfer support and shared pointer membership stay fixed at Hello.
    pub(crate) const LIVE_FIELDS: Self = Self::CONTROL_TARGET
        .union(Self::CONTROL_SOURCE)
        .union(Self::POINTER_ABSOLUTE)
        .union(Self::BROADCAST_TARGET)
        .union(Self::LAYOUT_SYNC)
        .union(Self::BLE_STANDBY)
        .union(Self::CLIP_TEXT)
        .union(Self::CLIP_FILES);

    /// Ignore unnegotiated or inconsistent updates. Preserve
    /// unrelated bits, including ones introduced by newer versions.
    pub(crate) fn with_availability(self, sent: Self, update: Self) -> Option<Self> {
        if !(sent & self).contains(Self::LIVE_AVAILABILITY)
            || !Self::LIVE_FIELDS.contains(update)
            || (self.contains(Self::SHARED_POINTER)
                && !update.contains(Self::CONTROL_SOURCE | Self::POINTER_ABSOLUTE))
            || (update.contains(Self::POINTER_ABSOLUTE) && !update.contains(Self::CONTROL_TARGET))
            || (update.contains(Self::BROADCAST_TARGET) && !update.contains(Self::POINTER_ABSOLUTE))
            || (update.contains(Self::LAYOUT_SYNC)
                && !update.intersects(Self::CONTROL_SOURCE | Self::CONTROL_TARGET))
        {
            return None;
        }
        Some(self.difference(Self::LIVE_FIELDS) | update)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Os {
    Macos,
    Windows,
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    High,
    Normal,
}

// ---------------------------------------------------------------- shared fields

/// `x, y, w, h` use a single logical space for all monitors on a device without overlap.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorInfo {
    /// ≤ [`MAX_MONITOR_ID_BYTES`].
    #[serde(deserialize_with = "bounded::monitor_id")]
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub scale_milli: u32,
    pub primary: bool,
}

/// Permissions I grant this peer. Enforcement is always local. The wire copy informs the peer's
/// UI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Perms {
    pub control: bool,
    pub broadcast: bool,
    pub clip_read: bool,
    pub clip_write: bool,
    pub files_send: bool,
    pub files_receive: bool,
}

/// Origin device for display only. Never use it for authorization.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub id: DeviceId,
    /// ≤ [`MAX_NAME_BYTES`].
    #[serde(deserialize_with = "bounded::name")]
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterEntry {
    pub id: DeviceId,
    /// ≤ [`MAX_NAME_BYTES`].
    #[serde(deserialize_with = "bounded::name")]
    pub name: String,
    pub files_receive: bool,
    /// Folder name only, up to [`MAX_LABEL_BYTES`].
    #[serde(deserialize_with = "bounded::label")]
    pub receive_label: String,
}

// ---------------------------------------------------------------- reasons

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ByeReason {
    VersionMismatch,
    Duplicate,
    Revoked,
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeasePurpose {
    Focus,
    Broadcast {
        monitor: u16,
    },
    /// Forward my input to the current pointer holder without an entry position. Only peers with
    /// `Caps::SHARED_POINTER` receive this message.
    Follow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    NoPermission,
    Busy,
    Locked,
    TakenOver,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    Released,
    Takeover,
    Locked,
    Sleep,
    MonitorsChanged,
    Revoked,
    Expired,
    Error,
}

/// `0` means the size is unknown without reading the contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipKind {
    Text { bytes: u32 },
    Files { count: u32, total: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipPayload {
    /// ≤ [`MAX_CLIP_TEXT_BYTES`].
    Text(#[serde(deserialize_with = "bounded::clip_text")] String),
    Files {
        offer: OfferId,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Drop,
    Clipboard,
    Drag,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKindWire {
    File,
    Directory,
}

/// Wire representation of `transfer_manifest::ManifestEntry`. The receiver runs
/// `transfer_manifest::validate` again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryWire {
    /// Relative path with `/` separators, up to [`MAX_ENTRY_PATH_BYTES`].
    #[serde(deserialize_with = "bounded::entry_path")]
    pub path: String,
    pub kind: EntryKindWire,
    pub size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectReason {
    Declined,
    NoPermission,
    Busy,
    NoSpace,
    InvalidManifest,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelReason {
    User,
    PeerGone,
    Revoked,
    Timeout,
    VerifyFailed,
    Error,
    // Append only. Earlier readers reject unknown postcard discriminants.
    NoSpace,
    SourceChanged,
}

impl CancelReason {
    /// Use the intersection of the two Hellos for this particular connection.
    /// A retained reply can outlive the connection that originally sent it.
    pub fn for_session(self, negotiated: Caps) -> Self {
        match self {
            Self::NoSpace | Self::SourceChanged if !negotiated.contains(Caps::TRANSFER_ERRORS) => {
                Self::Error
            }
            _ => self,
        }
    }
}

/// Wire representation of `layout_doc::LayoutMonitor`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutMonitorWire {
    #[serde(deserialize_with = "bounded::monitor_id")]
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Wire representation of `layout_doc::LayoutDevice`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutDeviceWire {
    pub device: DeviceId,
    pub x: i32,
    pub y: i32,
    #[serde(deserialize_with = "bounded::monitors")]
    pub monitors: Vec<LayoutMonitorWire>,
}

/// Wire representation of `layout_doc::UnplacedMonitor`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnplacedMonitorWire {
    pub device: DeviceId,
    #[serde(deserialize_with = "bounded::monitor_id")]
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryOutcome {
    /// `renamed` ≤ [`MAX_RENAMED_BYTES`].
    Published {
        #[serde(deserialize_with = "bounded::renamed")]
        renamed: Option<String>,
    },
    Skipped,
    Failed,
}

// ---------------------------------------------------------------- messages

/// Coordinates are fractions of one destination monitor (0..=65535).
/// No remote filesystem path or command crosses the link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FolderGesture {
    Enter {
        #[serde(deserialize_with = "bounded::monitor_id")]
        monitor: String,
        count: u16,
        x: u16,
        y: u16,
    },
    Move {
        x: u16,
        y: u16,
    },
    Release {
        x: u16,
        y: u16,
    },
    Cancel,
    Placed,
    Rejected,
}

/// Only on standby/1 before Hello. The smaller device ID selects the route.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RouteSwitch {
    Upgrade,
    Failover,
    Busy,
    ActiveLost(RouteKind),
}

/// Postcard uses variant indices on the wire. Append new variants only at the end.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Message {
    /// First message on both sides. Different versions trigger `Bye { VersionMismatch }`.
    Hello {
        version: u16,
        #[serde(deserialize_with = "bounded::name")]
        name: String,
        os: Os,
        caps: Caps,
        controller: bool,
        /// ≤ [`MAX_MONITORS`].
        #[serde(deserialize_with = "bounded::monitors")]
        monitors: Vec<MonitorInfo>,
        perms: Perms,
        #[serde(deserialize_with = "bounded::label")]
        receive_label: String,
    },
    MonitorsChanged {
        #[serde(deserialize_with = "bounded::monitors")]
        monitors: Vec<MonitorInfo>,
    },
    PermsChanged {
        perms: Perms,
    },
    /// Hub to target, up to [`MAX_ROSTER`] entries.
    Roster {
        #[serde(deserialize_with = "bounded::roster")]
        peers: Vec<RosterEntry>,
    },
    Ping {
        n: u32,
    },
    Pong {
        n: u32,
    },
    Bye {
        why: ByeReason,
    },

    LeaseRequest {
        purpose: LeasePurpose,
    },
    LeaseDenied {
        why: DenyReason,
    },
    LeaseEnded {
        id: [u8; 16],
        why: EndReason,
    },
    /// `labels` pairs each monitor index with its display number, up to [`MAX_IDENTIFY_LABELS`].
    Identify {
        secs: u8,
        #[serde(deserialize_with = "bounded::identify_labels")]
        labels: Vec<(u16, u16)>,
    },

    ClipAnnounce {
        version: u64,
        kind: ClipKind,
    },
    ClipFetch {
        version: u64,
    },
    ClipData {
        version: u64,
        #[serde(deserialize_with = "bounded::clip_text")]
        text: String,
    },
    /// The sender assigns a monotonic `version` per control session. Only the controller may set
    /// `explicit` for a manual send from the hub.
    ClipOffer {
        version: u64,
        origin: Origin,
        explicit: bool,
        payload: ClipPayload,
    },
    ClipResult {
        version: u64,
        applied: bool,
    },

    /// The hub asks the source to prepare clipboard files.
    TransferRequest {
        offer: OfferId,
        version: u64,
        destination: DeviceId,
    },
    /// Both `entries` and `hashes` are limited to [`MAX_TRANSFER_ENTRIES`].
    TransferOffer {
        offer: OfferId,
        origin: Origin,
        destination: DeviceId,
        purpose: Purpose,
        #[serde(deserialize_with = "bounded::entries")]
        entries: Vec<EntryWire>,
        #[serde(deserialize_with = "bounded::hashes")]
        hashes: Vec<[u8; 32]>,
    },
    /// `resume` holds `Receiver::position()`. `None` means all bytes have been verified.
    TransferAnswer {
        offer: OfferId,
        accept: bool,
        resume: Option<(u32, u64)>,
        why: Option<RejectReason>,
    },
    TransferCancel {
        offer: OfferId,
        why: CancelReason,
    },
    /// All staged content has been verified.
    TransferVerified {
        offer: OfferId,
    },
    /// Pair each top-level manifest index with its outcome, up to [`MAX_TRANSFER_ENTRIES`].
    ///
    /// The optional `renamed` information can exceed [`MAX_MSG_BYTES`] at 10,000 × 255 bytes.
    /// Senders must use [`transfer_done_bounded`] to drop trailing names until the message fits.
    /// Receivers must tolerate missing names.
    TransferDone {
        offer: OfferId,
        #[serde(deserialize_with = "bounded::outcomes")]
        entries: Vec<(u32, EntryOutcome)>,
    },

    DragBegin {
        offer: OfferId,
    },
    DragEnd {
        offer: OfferId,
        dropped: bool,
    },
    /// Synchronize layouts across control sessions (`Caps::LAYOUT_SYNC`).
    LayoutSync {
        revision: u64,
        updated_at_ms: u64,
        origin: DeviceId,
        auto: bool,
        #[serde(deserialize_with = "bounded::layout_devices")]
        devices: Vec<LayoutDeviceWire>,
        #[serde(deserialize_with = "bounded::layout_devices")]
        unplaced: Vec<DeviceId>,
        #[serde(deserialize_with = "bounded::layout_unplaced_monitors")]
        unplaced_monitors: Vec<UnplacedMonitorWire>,
    },
    ClipPrepareProgress {
        offer: OfferId,
        entries_seen: u32,
        bytes_hashed: u64,
    },
    /// The sender's view of the pointer holder (`Caps::SHARED_POINTER`). Higher `epoch` wins.
    Holder {
        holder: Option<DeviceId>,
        epoch: u64,
    },
    /// Display-only updates. Send only after negotiating PEER_METADATA.
    PeerMetadata {
        #[serde(deserialize_with = "bounded::name")]
        name: String,
        #[serde(deserialize_with = "bounded::label")]
        receive_label: String,
    },
    FolderDrag {
        offer: OfferId,
        event: FolderGesture,
    },
    /// Complete OS availability snapshot after negotiating LIVE_AVAILABILITY.
    /// Does not grant permissions or change the controller role.
    AvailabilityChanged {
        caps: Caps,
    },
    /// The user has accepted. Only TransferAnswer can open the data phase.
    /// Counts manifest entries, including directories and empty files.
    TransferPreparing {
        offer: OfferId,
        #[serde(deserialize_with = "bounded::prepared_entries")]
        prepared: u32,
    },
    RouteSwitch(RouteSwitch),
}

impl Message {
    /// High priority covers `LeaseRequest`, `LeaseDenied`, `LeaseEnded`, `Ping`, `Pong`, `Bye` and
    /// `Holder`. All other messages use Normal.
    pub fn priority(&self) -> Priority {
        match self {
            Message::LeaseRequest { .. }
            | Message::LeaseDenied { .. }
            | Message::LeaseEnded { .. }
            | Message::Ping { .. }
            | Message::Pong { .. }
            | Message::Bye { .. }
            | Message::Holder { .. } => Priority::High,
            _ => Priority::Normal,
        }
    }

    /// Only these messages may arrive in `Part` frames (tag 7).
    pub fn allowed_in_part(&self) -> bool {
        matches!(
            self,
            Message::ClipData { .. }
                | Message::ClipOffer { .. }
                | Message::TransferOffer { .. }
                | Message::TransferDone { .. }
                | Message::Roster { .. }
                | Message::LayoutSync { .. }
        )
    }

    /// Check every decoder field limit in `bounded::*`, including string byte lengths, collection
    /// counts and nested fields such as `MonitorInfo::id`, `Origin::name`, `EntryWire::path` and
    /// `EntryOutcome::Published::renamed`. Passing `validate` guarantees the receiving decoder
    /// accepts the field sizes (K-D2, M-5). [`encode_msg_frame`] and [`PartWriter`] separately
    /// enforce `MAX_INLINE_MSG_BYTES` and `MAX_MSG_BYTES`.
    ///
    /// Return `ErrorKind::InvalidInput` for a sender error. [`encode_msg_frame`],
    /// [`PartWriter::with_chunk`] and the mux validate before framing. Generic [`encode`] is
    /// infallible and allows deliberately oversized test messages.
    pub fn validate(&self) -> io::Result<()> {
        match self {
            Message::Hello {
                name,
                monitors,
                receive_label,
                ..
            } => {
                check_str("Hello.name", name, MAX_NAME_BYTES)?;
                check_monitors("Hello.monitors", monitors)?;
                check_str("Hello.receive_label", receive_label, MAX_LABEL_BYTES)
            }
            Message::FolderDrag { event, .. } => match event {
                FolderGesture::Enter { monitor, .. } => {
                    check_str("FolderDrag.monitor", monitor, MAX_MONITOR_ID_BYTES)
                }
                _ => Ok(()),
            },
            Message::PeerMetadata {
                name,
                receive_label,
            } => {
                check_str("PeerMetadata.name", name, MAX_NAME_BYTES)?;
                check_str("PeerMetadata.receive_label", receive_label, MAX_LABEL_BYTES)
            }
            Message::MonitorsChanged { monitors } => {
                check_monitors("MonitorsChanged.monitors", monitors)
            }
            Message::Roster { peers } => {
                check_len("Roster.peers", peers.len(), MAX_ROSTER)?;
                for p in peers {
                    check_str("Roster.peers.name", &p.name, MAX_NAME_BYTES)?;
                    check_str(
                        "Roster.peers.receive_label",
                        &p.receive_label,
                        MAX_LABEL_BYTES,
                    )?;
                }
                Ok(())
            }
            Message::Identify { labels, .. } => {
                check_len("Identify.labels", labels.len(), MAX_IDENTIFY_LABELS)
            }
            Message::ClipData { text, .. } => check_str("ClipData.text", text, MAX_CLIP_TEXT_BYTES),
            Message::ClipOffer {
                origin, payload, ..
            } => {
                check_str("ClipOffer.origin.name", &origin.name, MAX_NAME_BYTES)?;
                match payload {
                    ClipPayload::Text(t) => {
                        check_str("ClipOffer.payload.text", t, MAX_CLIP_TEXT_BYTES)
                    }
                    ClipPayload::Files { .. } => Ok(()),
                }
            }
            Message::TransferOffer {
                origin,
                entries,
                hashes,
                ..
            } => {
                check_str("TransferOffer.origin.name", &origin.name, MAX_NAME_BYTES)?;
                check_len("TransferOffer.entries", entries.len(), MAX_TRANSFER_ENTRIES)?;
                check_len("TransferOffer.hashes", hashes.len(), MAX_TRANSFER_ENTRIES)?;
                for e in entries {
                    check_str("TransferOffer.entries.path", &e.path, MAX_ENTRY_PATH_BYTES)?;
                }
                Ok(())
            }
            Message::TransferPreparing { prepared, .. } => check_len(
                "TransferPreparing.prepared",
                *prepared as usize,
                MAX_TRANSFER_ENTRIES,
            ),
            Message::TransferDone { entries, .. } => {
                check_len("TransferDone.entries", entries.len(), MAX_TRANSFER_ENTRIES)?;
                for (_, o) in entries {
                    if let EntryOutcome::Published {
                        renamed: Some(r), ..
                    } = o
                    {
                        check_str("TransferDone.entries.renamed", r, MAX_RENAMED_BYTES)?;
                    }
                }
                Ok(())
            }
            Message::LayoutSync {
                devices,
                unplaced,
                unplaced_monitors,
                ..
            } => {
                check_len("LayoutSync.devices", devices.len(), MAX_LAYOUT_DEVICES)?;
                for d in devices {
                    check_len(
                        "LayoutSync.devices.monitors",
                        d.monitors.len(),
                        MAX_MONITORS,
                    )?;
                    for m in &d.monitors {
                        check_str("LayoutMonitorWire.id", &m.id, MAX_MONITOR_ID_BYTES)?;
                    }
                }
                check_len("LayoutSync.unplaced", unplaced.len(), MAX_LAYOUT_DEVICES)?;
                check_len(
                    "LayoutSync.unplaced_monitors",
                    unplaced_monitors.len(),
                    MAX_LAYOUT_UNPLACED_MONITORS,
                )?;
                for um in unplaced_monitors {
                    check_str("UnplacedMonitorWire.id", &um.id, MAX_MONITOR_ID_BYTES)?;
                }
                Ok(())
            }
            // Variants without bounded fields. Explicit matching forces a decision for each new
            // variant.
            Message::PermsChanged { .. }
            | Message::RouteSwitch(_)
            | Message::AvailabilityChanged { .. }
            | Message::Ping { .. }
            | Message::Pong { .. }
            | Message::Bye { .. }
            | Message::LeaseRequest { .. }
            | Message::LeaseDenied { .. }
            | Message::LeaseEnded { .. }
            | Message::ClipAnnounce { .. }
            | Message::ClipFetch { .. }
            | Message::ClipResult { .. }
            | Message::TransferRequest { .. }
            | Message::TransferAnswer { .. }
            | Message::TransferCancel { .. }
            | Message::TransferVerified { .. }
            | Message::DragBegin { .. }
            | Message::ClipPrepareProgress { .. }
            | Message::Holder { .. }
            | Message::DragEnd { .. } => Ok(()),
        }
    }
}

fn over(field: &str, got: usize, max: usize, unit: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{field}: {got} {unit} exceeds limit {max}"),
    )
}

fn check_str(field: &str, s: &str, max: usize) -> io::Result<()> {
    if s.len() > max {
        return Err(over(field, s.len(), max, "bytes"));
    }
    Ok(())
}

fn check_len(field: &str, n: usize, max: usize) -> io::Result<()> {
    if n > max {
        return Err(over(field, n, max, "elements"));
    }
    Ok(())
}

fn check_monitors(field: &str, monitors: &[MonitorInfo]) -> io::Result<()> {
    check_len(field, monitors.len(), MAX_MONITORS)?;
    for m in monitors {
        check_str("MonitorInfo.id", &m.id, MAX_MONITOR_ID_BYTES)?;
    }
    Ok(())
}

fn varint_len(mut v: u64) -> usize {
    let mut n = 1;
    while v >= 0x80 {
        v >>= 7;
        n += 1;
    }
    n
}

/// Build a `TransferDone` within [`MAX_MSG_BYTES`] without changing the K-2 format (K-D1).
/// Preserve messages that already fit. Otherwise clear optional `renamed` fields from the end
/// until the message fits, retaining earlier names. Counting bytes per entry avoids re-encoding
/// and keeps cost linear.
///
/// Senders must use this helper for `TransferDone`. Receivers must tolerate absent `renamed`
/// values. [`Message::validate`] separately rejects counts above [`MAX_TRANSFER_ENTRIES`].
pub fn transfer_done_bounded(offer: OfferId, mut entries: Vec<(u32, EntryOutcome)>) -> Message {
    // Replace the empty envelope's one-byte zero count with the actual count as a varint.
    let empty = Message::TransferDone {
        offer,
        entries: Vec::new(),
    };
    let base = encode(&empty).len() - 1 + varint_len(entries.len() as u64);
    let mut total = base;
    for e in &entries {
        total += postcard::to_stdvec(e)
            .expect("entry serialization is infallible")
            .len();
    }
    if total > MAX_MSG_BYTES {
        for (_, outcome) in entries.iter_mut().rev() {
            if let EntryOutcome::Published { renamed } = outcome {
                if let Some(r) = renamed.take() {
                    // Keep the one-byte Option tag and remove the length varint and payload.
                    total -= varint_len(r.len() as u64) + r.len();
                    if total <= MAX_MSG_BYTES {
                        break;
                    }
                }
            }
        }
    }
    Message::TransferDone { offer, entries }
}

// ---------------------------------------------------------------- decoder limits

/// Bounded deserializers for `#[serde(deserialize_with = ...)]`.
///
/// Check limits before allocation (F-18). String visitors `visit_str` and `visit_borrowed_str`
/// check byte length before creating a `String`. Postcard already checks the remaining input
/// before returning a slice. Collection visitors reject excessive counts from `size_hint` before
/// allocation. Postcard's Slice flavor returns `None` if the count exceeds the remaining bytes.
/// Reject this in binary formats because each element takes at least one byte. Human-readable
/// formats such as JSON can omit the hint and use the count limit alone. Avoid serde's
/// `Vec::with_capacity(size_hint)` allocation of up to 1 MiB per collection. Appending one element
/// at a time ties memory use to actual input. Even a false `u32::MAX` prefix fails at the first
/// missing element without significant allocation.
pub mod bounded {
    use serde::de::{self, Deserialize, Deserializer, SeqAccess, Visitor};
    use std::fmt;
    use std::marker::PhantomData;

    use super::*;

    pub fn prepared_entries<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        let n = u32::deserialize(d)?;
        if n as usize > MAX_TRANSFER_ENTRIES {
            return Err(de::Error::custom("prepared count exceeds transfer limit"));
        }
        Ok(n)
    }

    struct StrVisitor(usize);

    impl<'de> Visitor<'de> for StrVisitor {
        type Value = String;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "a string of at most {} bytes", self.0)
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<String, E> {
            if v.len() > self.0 {
                return Err(E::invalid_length(v.len(), &self));
            }
            Ok(v.to_owned())
        }
        fn visit_string<E: de::Error>(self, v: String) -> Result<String, E> {
            if v.len() > self.0 {
                return Err(E::invalid_length(v.len(), &self));
            }
            Ok(v)
        }
    }

    /// `String` of up to `max` bytes.
    pub fn string_max<'de, D: Deserializer<'de>>(d: D, max: usize) -> Result<String, D::Error> {
        d.deserialize_str(StrVisitor(max))
    }

    struct OptStrVisitor(usize);

    impl<'de> Visitor<'de> for OptStrVisitor {
        type Value = Option<String>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "an optional string of at most {} bytes", self.0)
        }
        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            string_max(d, self.0).map(Some)
        }
    }

    /// `Option<String>` of up to `max` bytes when present.
    pub fn opt_string_max<'de, D: Deserializer<'de>>(
        d: D,
        max: usize,
    ) -> Result<Option<String>, D::Error> {
        d.deserialize_option(OptStrVisitor(max))
    }

    /// Limit, binary flag and element type.
    struct VecVisitor<T>(usize, bool, PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for VecVisitor<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "a sequence of at most {} elements", self.0)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            match seq.size_hint() {
                Some(n) if n > self.0 => return Err(de::Error::invalid_length(n, &self)),
                // Postcard returns `None` when the declared count exceeds the remaining bytes.
                // Each binary element must occupy at least one byte.
                None if self.1 => {
                    return Err(de::Error::custom("sequence length exceeds remaining input"))
                }
                _ => {}
            }
            // Grow only as elements arrive. Avoid `with_capacity`.
            let mut out = Vec::new();
            while let Some(item) = seq.next_element()? {
                if out.len() >= self.0 {
                    return Err(de::Error::invalid_length(out.len() + 1, &self));
                }
                out.push(item);
            }
            Ok(out)
        }
    }

    /// `Vec<T>` with up to `max` elements and no preallocation.
    pub fn vec_max<'de, D, T>(d: D, max: usize) -> Result<Vec<T>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        let binary = !d.is_human_readable();
        d.deserialize_seq(VecVisitor(max, binary, PhantomData))
    }

    macro_rules! string_fns {
        ($($name:ident = $max:expr),* $(,)?) => {$(
            pub fn $name<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
                string_max(d, $max)
            }
        )*};
    }
    string_fns! {
        name = MAX_NAME_BYTES,
        label = MAX_LABEL_BYTES,
        monitor_id = MAX_MONITOR_ID_BYTES,
        clip_text = MAX_CLIP_TEXT_BYTES,
        entry_path = MAX_ENTRY_PATH_BYTES,
    }

    pub fn renamed<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        opt_string_max(d, MAX_RENAMED_BYTES)
    }

    macro_rules! vec_fns {
        ($($name:ident = $max:expr),* $(,)?) => {$(
            pub fn $name<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
            where
                D: Deserializer<'de>,
                T: Deserialize<'de>,
            {
                vec_max(d, $max)
            }
        )*};
    }
    vec_fns! {
        monitors = MAX_MONITORS,
        roster = MAX_ROSTER,
        layout_devices = MAX_LAYOUT_DEVICES,
        layout_unplaced_monitors = MAX_LAYOUT_UNPLACED_MONITORS,
        identify_labels = MAX_IDENTIFY_LABELS,
        entries = MAX_TRANSFER_ENTRIES,
        hashes = MAX_TRANSFER_ENTRIES,
        outcomes = MAX_TRANSFER_ENTRIES,
    }
}

// ---------------------------------------------------------------- codec

pub(crate) fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// Decode exactly one postcard value consuming all of `bytes`. Reject lengths above `max` before
/// decoding. All errors are `InvalidData`.
pub(crate) fn decode_limited<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    max: usize,
) -> io::Result<T> {
    if bytes.len() > max {
        return Err(invalid(format!(
            "input {} bytes exceeds limit {max}",
            bytes.len()
        )));
    }
    let (value, rest) =
        postcard::take_from_bytes::<T>(bytes).map_err(|e| invalid(format!("decode: {e}")))?;
    if !rest.is_empty() {
        return Err(invalid(format!("{} trailing bytes", rest.len())));
    }
    Ok(value)
}

/// Infallible postcard encoding without field or size checks. Senders must call
/// [`Message::validate`] and check the encoded size.
pub fn encode(msg: &Message) -> Vec<u8> {
    postcard::to_stdvec(msg).expect("Message serialization is infallible")
}

/// Reject input above [`MAX_MSG_BYTES`], trailing bytes, unknown variants, oversized strings or
/// collections and truncated data. All errors are `ErrorKind::InvalidData`.
pub fn decode(bytes: &[u8]) -> io::Result<Message> {
    decode_limited(bytes, MAX_MSG_BYTES)
}

// ---------------------------------------------------------------- frame tag 6 / 7

/// A tag 6 (`Msg`) body contains one encoded message up to [`MAX_INLINE_MSG_BYTES`]. Use
/// [`PartWriter`] for larger messages.
///
/// Call [`Message::validate`] first and report `InvalidInput` on failure.
pub fn encode_msg_frame(msg: &Message) -> io::Result<Vec<u8>> {
    msg.validate()?;
    let bytes = encode(msg);
    if bytes.len() > MAX_INLINE_MSG_BYTES {
        return Err(invalid(format!(
            "message {} bytes exceeds inline limit {MAX_INLINE_MSG_BYTES}",
            bytes.len()
        )));
    }
    Ok(bytes)
}

/// Reject tag 6 bodies above [`MAX_INLINE_MSG_BYTES`] before decoding.
pub fn decode_msg_frame(body: &[u8]) -> io::Result<Message> {
    decode_limited(body, MAX_INLINE_MSG_BYTES)
}

/// `Part` header length for stream, index and total length, each a big-endian u32.
pub const PART_HEADER_BYTES: usize = 12;

/// Parsed tag 7 frame body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartFrame<'a> {
    pub stream: u32,
    pub index: u32,
    pub total_len: u32,
    pub chunk: &'a [u8],
}

/// Build a tag 7 frame body. Reject an empty `chunk` or one larger than [`MAX_PART_BYTES`].
pub fn encode_part(stream: u32, index: u32, total_len: u32, chunk: &[u8]) -> io::Result<Vec<u8>> {
    if chunk.is_empty() || chunk.len() > MAX_PART_BYTES {
        return Err(invalid("part chunk size out of range"));
    }
    let mut out = Vec::with_capacity(PART_HEADER_BYTES + chunk.len());
    out.extend_from_slice(&stream.to_be_bytes());
    out.extend_from_slice(&index.to_be_bytes());
    out.extend_from_slice(&total_len.to_be_bytes());
    out.extend_from_slice(chunk);
    Ok(out)
}

/// Parse a tag 7 body. Reject truncated headers, empty chunks and chunks above [`MAX_PART_BYTES`].
pub fn decode_part(body: &[u8]) -> io::Result<PartFrame<'_>> {
    if body.len() <= PART_HEADER_BYTES {
        return Err(invalid("part frame too short"));
    }
    let word = |i: usize| u32::from_be_bytes(body[i..i + 4].try_into().expect("4 bytes"));
    let chunk = &body[PART_HEADER_BYTES..];
    if chunk.len() > MAX_PART_BYTES {
        return Err(invalid("part chunk exceeds MAX_PART_BYTES"));
    }
    Ok(PartFrame {
        stream: word(0),
        index: word(4),
        total_len: word(8),
        chunk,
    })
}

/// Split one encoded `Message` into consecutive tag 7 bodies indexed from zero. Each iterator item
/// is a `Vec<u8>` ready for framing.
///
/// `new` rejects messages that fail `allowed_in_part()` or [`Message::validate`], empty encodings,
/// encodings over [`MAX_MSG_BYTES`] and chunk sizes outside 1..=[`MAX_PART_BYTES`]. An example is
/// `TransferDone` with 10,000 maximum-length new names. Validation failures return `InvalidInput`.
#[derive(Debug)]
pub struct PartWriter {
    stream: u32,
    data: Vec<u8>,
    chunk: usize,
    offset: usize,
    index: u32,
}

impl PartWriter {
    /// Fast route chunks of [`MAX_PART_BYTES`].
    pub fn new(stream: u32, msg: &Message) -> io::Result<Self> {
        Self::with_chunk(stream, msg, MAX_PART_BYTES)
    }

    /// Slow route chunks of [`MAX_PART_BYTES_SLOW`].
    pub fn new_slow(stream: u32, msg: &Message) -> io::Result<Self> {
        Self::with_chunk(stream, msg, MAX_PART_BYTES_SLOW)
    }

    pub fn with_chunk(stream: u32, msg: &Message, chunk: usize) -> io::Result<Self> {
        if chunk == 0 || chunk > MAX_PART_BYTES {
            return Err(invalid("part chunk size out of range"));
        }
        if !msg.allowed_in_part() {
            return Err(invalid("message kind is not allowed in Part"));
        }
        msg.validate()?;
        Self::from_validated(stream, encode(msg), chunk)
    }

    /// Validated payload eligible for `Part`. The caller has checked the chunk size.
    pub(crate) fn from_validated(stream: u32, data: Vec<u8>, chunk: usize) -> io::Result<Self> {
        debug_assert!((1..=MAX_PART_BYTES).contains(&chunk));
        if data.is_empty() || data.len() > MAX_MSG_BYTES {
            return Err(invalid(format!(
                "message {} bytes exceeds MAX_MSG_BYTES {MAX_MSG_BYTES}",
                data.len()
            )));
        }
        Ok(Self {
            stream,
            data,
            chunk,
            offset: 0,
            index: 0,
        })
    }

    /// Total encoded message length.
    pub fn total_len(&self) -> usize {
        self.data.len()
    }
}

impl Iterator for PartWriter {
    type Item = Vec<u8>;
    fn next(&mut self) -> Option<Vec<u8>> {
        if self.offset >= self.data.len() {
            return None;
        }
        let end = (self.offset + self.chunk).min(self.data.len());
        // A valid chunk and total <= MAX_MSG_BYTES < u32::MAX guarantee encode_part succeeds.
        let frame = encode_part(
            self.stream,
            self.index,
            self.data.len() as u32,
            &self.data[self.offset..end],
        )
        .expect("chunk validated in constructor");
        self.offset = end;
        self.index += 1;
        Some(frame)
    }
}

#[derive(Debug)]
struct PartStream {
    total: usize,
    next_index: u32,
    buf: Vec<u8>,
}

/// Reassemble `Part` messages for one connection with a per-connection stream limit.
///
/// `push(body)` accepts tag 7 bodies. It returns `Ok(Some(msg))` on completion and `Ok(None)`
/// while waiting. Close the connection on any `InvalidData` protocol error. Each stream starts at
/// index zero and increments by exactly one. Its declared total must stay constant within
/// 1..=[`MAX_MSG_BYTES`]. Reject new streams at [`MAX_PART_STREAMS`] and payloads exceeding the
/// declared total. Grow memory only for received chunks. At the exact total, decode with field
/// limits, reject messages disallowed by `allowed_in_part()` and free the stream ID for reuse.
#[derive(Debug, Default)]
pub struct PartReader {
    streams: std::collections::HashMap<u32, PartStream>,
}

impl PartReader {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of open streams.
    pub fn open_streams(&self) -> usize {
        self.streams.len()
    }

    pub fn push(&mut self, body: &[u8]) -> io::Result<Option<Message>> {
        self.push_observed(body, |_, _| {})
    }

    /// Observe the prefix only after accepting an in-order fragment. This
    /// never skips the full decode and validation at the end of the stream.
    pub(crate) fn push_observed(
        &mut self,
        body: &[u8],
        pending: impl FnOnce(&[u8], usize),
    ) -> io::Result<Option<Message>> {
        let part = decode_part(body)?;
        let total = part.total_len as usize;
        if total == 0 || total > MAX_MSG_BYTES {
            return Err(invalid("part total length out of range"));
        }
        if !self.streams.contains_key(&part.stream) {
            if self.streams.len() >= MAX_PART_STREAMS {
                return Err(invalid("too many concurrent part streams"));
            }
            if part.index != 0 {
                return Err(invalid("first part of a stream must have index 0"));
            }
            self.streams.insert(
                part.stream,
                PartStream {
                    total,
                    next_index: 0,
                    buf: Vec::new(),
                },
            );
        }
        let st = self.streams.get_mut(&part.stream).expect("inserted above");
        let fail = |this: &mut Self, why: &str| {
            this.streams.remove(&part.stream);
            Err(invalid(why.to_owned()))
        };
        if st.total != total {
            return fail(self, "part total length changed within a stream");
        }
        if part.index != st.next_index {
            return fail(self, "part out of order");
        }
        if st.buf.len() + part.chunk.len() > st.total {
            return fail(self, "part data exceeds declared total length");
        }
        st.buf.extend_from_slice(part.chunk);
        st.next_index += 1;
        if st.buf.len() < st.total {
            pending(&st.buf, st.total);
            return Ok(None);
        }
        let done = self.streams.remove(&part.stream).expect("present");
        let msg = decode(&done.buf)?;
        if !msg.allowed_in_part() {
            return Err(invalid("message kind is not allowed in Part"));
        }
        Ok(Some(msg))
    }
}

// ---------------------------------------------------------------- frozen contract types

/// Route class determines lease parameters, `Part` size and file limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteClass {
    Fast,
    Slow,
}

/// Engine operating limits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    /// Maximum file size on fast routes (LAN and loopback).
    pub max_file_bytes_fast: u64,
    /// Maximum file size on slow routes (Tailscale relay and BLE), initially 5 MiB.
    pub max_file_bytes_slow: u64,
    /// Two concurrent transfers.
    pub max_concurrent_transfers: u32,
    /// Private clipboard file cache quota of 2 GiB.
    pub cache_quota_bytes: u64,
    /// Keep `Suspended` transfer staging for 120 seconds.
    pub suspend_retain_secs: u64,
    /// Maximum clipboard text size in bytes.
    pub max_clip_text_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_file_bytes_fast: 64 * 1024 * 1024 * 1024,
            max_file_bytes_slow: 5 * 1024 * 1024,
            max_concurrent_transfers: 2,
            cache_quota_bytes: 2 * 1024 * 1024 * 1024,
            suspend_retain_secs: 120,
            max_clip_text_bytes: 1024 * 1024,
        }
    }
}

impl Limits {
    pub fn max_file_bytes(&self, class: RouteClass) -> u64 {
        match class {
            RouteClass::Fast => self.max_file_bytes_fast,
            RouteClass::Slow => self.max_file_bytes_slow,
        }
    }
}

/// Lease duration, heartbeat interval and grant deadline.
pub type LeaseTiming = (Duration, Duration, Duration);

/// LAN/loopback: 750 ms, 200 ms, 500 ms.
pub const LEASE_FAST_DEFAULT: LeaseTiming = (
    Duration::from_millis(750),
    Duration::from_millis(200),
    Duration::from_millis(500),
);
/// Slow routes use 1500 ms, 400 ms and 1500 ms respectively.
pub const LEASE_SLOW_DEFAULT: LeaseTiming = (
    Duration::from_millis(1500),
    Duration::from_millis(400),
    Duration::from_millis(1500),
);

/// Active peer route determining [`RouteClass`] (D-04). IPC uses `"lan" | "tailscale" | "ble" |
/// "loopback"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteKind {
    Lan,
    Tailscale,
    Ble,
    Loopback,
}

// ---------------------------------------------------------------- focus

/// Router focus and hook view (`SharingHooks`). IPC uses `engine::api::FocusState` separately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FocusView {
    Local,
    Peer(DeviceId),
    Broadcast { members: Vec<DeviceId> },
}

/// Router target for `EngineCommand::Focus`. IPC uses `{ "type": "local" }` or `{ "type": "peer",
/// "peer": "<hex>" }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "peer", rename_all = "snake_case")]
pub enum FocusTarget {
    Local,
    // The `layout_doc::hexid` helpers (id32, id32_opt, id32_vec, id32_set, id32_map) implement the
    // frozen K-5/K-6 contract.
    Peer(#[serde(with = "crate::layout_doc::hexid::id32")] DeviceId),
}

// ---------------------------------------------------------------- wire tags

/// First byte of a control frame (K-1). Frame tags 1–7 occupy a separate namespace from
/// [`InputKind`] payload kinds 0–6.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrameTag {
    Grant = 1,
    Challenge = 2,
    Response = 3,
    Input = 4,
    End = 5,
    /// `Msg` carries one encoded message. See [`encode_msg_frame`].
    Msg = 6,
    /// `Part` carries a chunk of a large message. See [`encode_part`].
    Part = 7,
}

impl FrameTag {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for FrameTag {
    /// Unknown byte value.
    type Error = u8;
    fn try_from(v: u8) -> Result<Self, u8> {
        Ok(match v {
            1 => Self::Grant,
            2 => Self::Challenge,
            3 => Self::Response,
            4 => Self::Input,
            5 => Self::End,
            6 => Self::Msg,
            7 => Self::Part,
            other => return Err(other),
        })
    }
}

/// First byte of an `Input` payload (K-1). Kinds 0–6 occupy a separate namespace from [`FrameTag`]
/// values 1–7.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputKind {
    KeyDown = 0,
    KeyUp = 1,
    ButtonDown = 2,
    ButtonUp = 3,
    Motion = 4,
    Scroll = 5,
    MoveTo = 6,
}

impl InputKind {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for InputKind {
    /// Unknown byte value.
    type Error = u8;
    fn try_from(v: u8) -> Result<Self, u8> {
        Ok(match v {
            0 => Self::KeyDown,
            1 => Self::KeyUp,
            2 => Self::ButtonDown,
            3 => Self::ButtonUp,
            4 => Self::Motion,
            5 => Self::Scroll,
            6 => Self::MoveTo,
            other => return Err(other),
        })
    }
}

#[cfg(test)]
mod tests;
