//! Local diagnostics only. Keep this schema free of identifiers, free-form
//! strings, input content, absolute timestamps, and pointer coordinates.
use crate::proto::DenyReason;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeOrigin {
    Physical,
    Injected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeMode {
    Classic,
    Shared,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HolderRole {
    Local,
    Remote,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeState {
    Local,
    Switching,
}

pub use crate::router::PhysicalHeld;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeFailure {
    Held,
    Offline,
    Mode,
    Display,
    Denied(DenyReason),
    Timeout,
    Layout,
    Suppress,
    Park,
    Relative,
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EdgeOutcome {
    Unmatched,
    Disarmed,
    Blocked,
    Requested,
    Cancelled,
    Entered,
    Failed { reason: EdgeFailure },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdgeAttempt {
    /// Milliseconds from the first recorded attempt in this controller.
    pub offset_ms: u64,
    pub origin: EdgeOrigin,
    /// No negotiated mode or generation exists for an offline destination.
    pub mode: Option<EdgeMode>,
    pub holder: HolderRole,
    pub state: EdgeState,
    pub armed: bool,
    pub segment_matched: bool,
    pub outward: bool,
    pub tracked_held: usize,
    pub physical_held: PhysicalHeld,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_summary: Option<crate::ports::HeldSummary>,
    pub generation: Option<u64>,
    pub outcome: EdgeOutcome,
    pub elapsed_ms: u64,
}
