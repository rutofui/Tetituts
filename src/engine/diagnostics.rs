//! Local-only telemetry. Never enqueue input, errors with messages, or snapshots.
use super::api::{EdgeFailure, EdgeOutcome, Settings};
use super::control::{CtlEvent, TargetEvent};
use crate::ports::{CaptureMode, ForceReason, PermStatus};
use crate::proto::{DeviceId, RouteClass};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc, Arc,
};
use std::time::SystemTime;

pub use super::control::{LeaseOutcome, SourceState};

/// Only stable, anonymous transitions. Never include a hostname or OS message.
#[derive(Clone, Copy, Debug)]
pub enum ConnectionEvent {
    Dialing,
    DialFailed(std::io::ErrorKind),
    TransportLost(std::io::ErrorKind),
    LanRestored,
    Standby(crate::proto::RouteKind),
    Switching(crate::proto::RouteKind),
    Active(crate::proto::RouteKind),
}

#[derive(Clone, Copy)]
pub enum Event {
    Start,
    Roles {
        controller: bool,
        listening: bool,
        shared: bool,
    },
    Permissions(PermStatus),
    Session {
        peer: DeviceId,
        up: bool,
        class: RouteClass,
    },
    Connection {
        peer: DeviceId,
        event: ConnectionEvent,
    },
    Lease {
        peer: DeviceId,
        incoming: bool,
        outcome: LeaseOutcome,
    },
    Edge {
        outcome: EdgeOutcome,
        blocked: Option<EdgeFailure>,
    },
    Capture(SourceState),
    Mode(CaptureMode),
    ForceLocal(ForceReason),
    Tap(crate::ports::TapEvent),
    HeldBlocked {
        tracked: usize,
        physical: super::api::PhysicalHeld,
        summary: Option<crate::ports::HeldSummary>,
    },
    Shortcut,
    BringHere,
    TakeOver,
    Error(std::io::ErrorKind),
    CommandFailed,
    Notice(NoticeCode),
}

// Only compiled notice identifiers may cross the logging boundary.
#[derive(Clone, Copy)]
pub struct NoticeCode(&'static str);
impl NoticeCode {
    pub fn get(self) -> &'static str {
        self.0
    }
    pub fn classify(code: &str) -> Self {
        const CODES: &[&str] = &[
            "peers_rusak",
            "profile_devices",
            "profile_layout",
            "profile_settings",
            "listen_gagal",
            "pairing_tidak_tuntas",
            "gagal_simpan",
            "versi_tidak_cocok",
            "fokus_tidak_tersedia",
            "edge_failed",
            "lease_berakhir",
            "remote_button_interrupted",
            "capture_berhenti",
            "capture_pemulihan",
            "identify",
            "tautan_macet",
            "alamat_manual_penuh",
            "files_peer_offline",
            "files_no_permission",
            "file_too_large",
            "nothing_to_send",
            "source_changed",
            "transfer_queue_full",
            "transfer_protocol_violation",
            "files_skipped",
            "files_publish_unsupported",
            "belum_tersedia",
            "bukan_pengendali",
            "peer_tidak_dikenal",
            "tidak_diizinkan",
            "edge_send",
            "edge_send_failed",
            "invalid_name",
            "shortcut_failed",
            "shortcut_restored",
            "shortcut_reset",
            "autostart_failed",
            "autostart_restored",
            "folder_penerimaan",
            "ble",
            "tray",
        ];
        Self(
            CODES
                .iter()
                .copied()
                .find(|&known| known == code)
                .unwrap_or("unknown"),
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct Diagnostics(Option<Arc<Producer>>);
#[derive(Debug)]
struct Producer {
    enabled: AtomicBool,
    dropped: Arc<AtomicUsize>,
    tx: mpsc::SyncSender<(SystemTime, Event)>,
}

impl Diagnostics {
    pub fn channel() -> (Self, mpsc::Receiver<(SystemTime, Event)>, Arc<AtomicUsize>) {
        let (tx, rx) = mpsc::sync_channel(512);
        let dropped = Arc::new(AtomicUsize::new(0));
        (
            Self(Some(Arc::new(Producer {
                enabled: AtomicBool::new(false),
                dropped: dropped.clone(),
                tx,
            }))),
            rx,
            dropped,
        )
    }

    pub fn record(&self, event: Event) {
        if let Some(p) = &self.0 {
            if p.enabled.load(Ordering::Relaxed)
                && p.tx.try_send((SystemTime::now(), event)).is_err()
            {
                p.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn configure(&self, s: &Settings) {
        if let Some(p) = &self.0 {
            if !p.enabled.swap(s.diagnostics, Ordering::Relaxed) && s.diagnostics {
                self.record(Event::Start);
            }
            self.record(Event::Roles {
                controller: s.controller,
                listening: s.listening,
                shared: super::shared_mode(s),
            });
        }
    }

    pub(super) fn control(&self, e: &CtlEvent) {
        self.record(match *e {
            CtlEvent::Source(state) => Event::Capture(state),
            CtlEvent::LeaseOutcome { peer, outcome, .. } => Event::Lease {
                peer,
                incoming: false,
                outcome,
            },
            CtlEvent::Target(TargetEvent::LeaseStarted { peer, .. }) => Event::Lease {
                peer,
                incoming: true,
                outcome: LeaseOutcome::Granted,
            },
            CtlEvent::Target(TargetEvent::LeaseEnded { peer, why, .. }) => Event::Lease {
                peer,
                incoming: true,
                outcome: LeaseOutcome::Ended(why),
            },
            CtlEvent::Target(TargetEvent::ApplyFailed(kind) | TargetEvent::ReleaseFailed(kind)) => {
                Event::Error(kind)
            }
            _ => return,
        });
    }
}
