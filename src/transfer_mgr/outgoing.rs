//! Local file selection, manifest preparation and sending an offer.

use super::{
    label_of, notice, send_allowed, top_level, BTreeMap, CancelReason, CleanupReason, DeviceId,
    Effect, Instant, JobFlags, ManifestOutcome, Message, OfferId, PathBuf, Phase, Purpose, Role,
    RouteClass, TransferMgr, TransferState, Xfer, ANSWER_TIMEOUT, MAX_QUEUED,
};

use crate::transfer_manifest::{EntryKind, ValidatedManifest};

/// Only validated, relative names enter the user-facing notice. Never display
/// the local source path or an arbitrary file system error.
#[derive(Debug)]
pub(crate) struct FileLimitError {
    name: String,
    route: RouteClass,
    limit: u64,
}

impl FileLimitError {
    pub(crate) fn check(
        manifest: &ValidatedManifest,
        route: RouteClass,
        limit: u64,
    ) -> Result<(), Self> {
        if let Some(file) = manifest
            .entries()
            .iter()
            .find(|entry| entry.kind == EntryKind::File && entry.size > limit)
        {
            return Err(Self {
                name: file.path.clone(),
                route,
                limit,
            });
        }
        Ok(())
    }
}

impl std::fmt::Display for FileLimitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let limit = match self.limit {
            n if n > 0 && n.is_multiple_of(1 << 30) => format!("{} GiB", n >> 30),
            n if n > 0 && n.is_multiple_of(1 << 20) => format!("{} MiB", n >> 20),
            1 => "1 byte".to_owned(),
            n => format!("{n} bytes"),
        };
        if self.route == RouteClass::Slow {
            write!(f, "\"{}\" is too large for this route. Bluetooth and relayed or unconfirmed Tailscale connections allow {limit} per file. For a direct IP route, connect both computers to the same local network and try again.", self.name)
        } else {
            write!(
                f,
                "\"{}\" exceeds the file size limit of {limit}.",
                self.name
            )
        }
    }
}

impl std::error::Error for FileLimitError {}

impl TransferMgr {
    /// `EngineCommand::SendFiles`. `peer` = hop kendali; `destination` = tujuan
    /// akhir (sama dengan `peer` kecuali zona drop B -> C lewat hub). `offer`
    /// dibuat pemanggil (acak). Tanpa izin/peer: hanya `Notice`. Melebihi batas
    /// bersamaan: antre lokal (`Queued`, tampil `Offered`).
    pub fn send_files(
        &mut self,
        now: Instant,
        offer: OfferId,
        peer: DeviceId,
        destination: DeviceId,
        paths: Vec<PathBuf>,
        purpose: Purpose,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        if paths.is_empty() || self.xfers.get(&offer).is_some_and(|x| !x.is_terminal()) {
            return out;
        }
        let Some(env) = self.peers.get(&peer).filter(|e| e.connected).cloned() else {
            out.push(notice(
                "files_peer_offline",
                "The destination computer is not connected.",
            ));
            return out;
        };
        if !send_allowed(&env.perms, purpose)
            || (destination != peer && (!env.peer_is_controller || !env.perms.control))
        {
            out.push(notice(
                "files_no_permission",
                "Sending files to that computer is not allowed.",
            ));
            return out;
        }
        let queued = self
            .xfers
            .values()
            .filter(|x| x.phase == Phase::Queued)
            .count();
        let slot = self.has_slot((purpose == Purpose::Clipboard).then_some(offer));
        if !slot && queued >= MAX_QUEUED {
            out.push(notice(
                "transfer_queue_full",
                "Too many transfers are waiting. Wait for one to finish, then send the files again.",
            ));
            return out;
        }
        let label = label_of(&paths, |path| {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned()
        });
        let x = Xfer {
            seq: self.bump(),
            offer,
            role: Role::Out,
            peer,
            peer2: None,
            destination,
            origin: self.me.clone(),
            purpose,
            phase: if slot {
                Phase::Manifesting
            } else {
                Phase::Queued
            },
            terminal: None,
            paths,
            entries: Vec::new(),
            hashes: Vec::new(),
            top: Vec::new(),
            label,
            total: 0,
            done: 0,
            flags: JobFlags::new(env.lease_active),
            deadline: None,
            conflict_deadline: None,
            setup: None,
            data_accepted: false,
            claimed: [false; 2],
            retries: 0,
            retry_high_water: 0,
            conflicts: Default::default(),
            outcomes: BTreeMap::new(),
            partial: None,
            last_emit: None,
            dirty: false,
            finished_at: None,
        };
        if slot {
            out.push(Effect::BuildManifest {
                offer,
                paths: x.paths.clone(),
                cancel: x.flags.cancel.clone(),
            });
        }
        self.xfers.insert(offer, x);
        self.emit(now, offer, true, &mut out);
        out
    }

    /// Hasil `Effect::BuildManifest`. Memeriksa izin dan batas ukuran per kelas
    /// rute sebelum menawarkan; berkas > batas: tidak ditawarkan + `Notice`.
    pub fn manifest_ready(
        &mut self,
        now: Instant,
        offer: OfferId,
        outcome: ManifestOutcome,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get(&offer) else {
            return out;
        };
        if x.role != Role::Out || x.phase != Phase::Manifesting {
            return out;
        }
        let peer = x.peer;
        let (manifest, hashes) = match outcome {
            ManifestOutcome::Ready { manifest, hashes } => (manifest, hashes),
            ManifestOutcome::SourceChanged => {
                out.push(notice(
                    "source_changed",
                    "The source file changed during the scan.",
                ));
                self.end(
                    now,
                    offer,
                    TransferState::Failed {
                        why: "source_changed".into(),
                    },
                    CleanupReason::SourceChanged,
                    None,
                    None,
                    &mut out,
                );
                return out;
            }
            ManifestOutcome::Failed(why) => {
                self.end(
                    now,
                    offer,
                    TransferState::Failed { why },
                    CleanupReason::Failed,
                    None,
                    None,
                    &mut out,
                );
                return out;
            }
        };
        let env = self.peers.get(&peer).cloned();
        let ok = env.as_ref().is_some_and(|e| e.connected) && self.offer_allowed(offer);
        let Some(env) = env.filter(|_| ok) else {
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "peer_unavailable".into(),
                },
                CleanupReason::Failed,
                None,
                None,
                &mut out,
            );
            return out;
        };
        let total = manifest.total_file_bytes();
        if manifest.entries().is_empty() {
            out.push(notice(
                "nothing_to_send",
                "There are no files that can be sent.",
            ));
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "nothing_to_send".into(),
                },
                CleanupReason::Failed,
                None,
                None,
                &mut out,
            );
            return out;
        }
        // Check again just before the offer. The route can change while a
        // large file is being read or the manifest worker is queued.
        if let Err(error) =
            FileLimitError::check(&manifest, env.route, self.limits.max_file_bytes(env.route))
        {
            out.push(notice("file_too_large", &error.to_string()));
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "file_too_large".into(),
                },
                CleanupReason::Failed,
                None,
                None,
                &mut out,
            );
            return out;
        }
        let entries = manifest.into_wire();
        let msg = {
            let x = &self.xfers[&offer];
            Message::TransferOffer {
                offer,
                origin: self.me.clone(),
                destination: x.destination,
                purpose: x.purpose,
                entries: entries.clone(),
                hashes: hashes.clone(),
            }
        };
        if crate::proto::encode(&msg).len() > crate::proto::MAX_MSG_BYTES {
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "invalid_manifest".into(),
                },
                CleanupReason::Failed,
                None,
                None,
                &mut out,
            );
            return out;
        }
        let x = self.xfers.get_mut(&offer).expect("ada");
        x.total = total;
        x.top = top_level(&entries);
        x.label = label_of(&x.top, |(_, name)| name.clone());
        x.entries = entries;
        x.hashes = hashes;
        x.phase = Phase::Offered;
        x.deadline = Some(now + ANSWER_TIMEOUT);
        out.push(Effect::Send { peer, msg });
        self.emit(now, offer, true, &mut out);
        out
    }

    /// The local control queue rejected a file offer. There is no answer to wait for.
    pub(crate) fn offer_not_sent(
        &mut self,
        now: Instant,
        offer: OfferId,
        peer: DeviceId,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        if self.xfers.get(&offer).is_some_and(|x| {
            x.phase == Phase::Offered
                && x.purpose != Purpose::Clipboard
                && x.peer2.unwrap_or(x.peer) == peer
        }) {
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "offer_not_sent".into(),
                },
                CleanupReason::Failed,
                Some(CancelReason::Error),
                Some(peer),
                &mut out,
            );
        }
        out
    }
}
