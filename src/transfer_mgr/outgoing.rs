//! Local file selection, manifest preparation and sending an offer.

use super::{
    file_total, label_of, notice, offer_msg, send_allowed, top_level, BTreeMap, CancelReason,
    CleanupReason, DeviceId, Effect, EntryKind, EntryKindWire, EntryWire, Instant, JobFlags,
    ManifestOutcome, Message, OfferId, PathBuf, Phase, Purpose, Role, RouteClass, TransferMgr,
    TransferState, ValidatedManifest, Xfer, ANSWER_TIMEOUT, MAX_QUEUED,
};

fn to_wire(manifest: &ValidatedManifest) -> Vec<EntryWire> {
    manifest
        .entries()
        .iter()
        .map(|e| EntryWire {
            path: e.path.clone(),
            kind: match e.kind {
                EntryKind::File => EntryKindWire::File,
                EntryKind::Directory => EntryKindWire::Directory,
            },
            size: e.size,
        })
        .collect()
}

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
                "The destination device is not connected.",
            ));
            return out;
        };
        if !send_allowed(&env.perms, purpose) {
            out.push(notice(
                "files_no_permission",
                "You do not have permission to send files to this device.",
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
            out.push(notice("transfer_queue_full", "Antrean transfer penuh."));
            return out;
        }
        let names: Vec<String> = paths
            .iter()
            .map(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.to_string_lossy().into_owned())
            })
            .collect();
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
            label: label_of(&names),
            total: 0,
            done: 0,
            flags: JobFlags::new(env.lease_active),
            deadline: None,
            conflict_deadline: None,
            claimed: [false; 2],
            retries: 0,
            conflicts: Vec::new(),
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
        let entries = to_wire(&manifest);
        if entries.is_empty() {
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
        let limit = self.limits.max_file_bytes(env.route);
        if let Some(big) = entries
            .iter()
            .find(|e| e.kind == EntryKindWire::File && e.size > limit)
        {
            let msg = if env.route == RouteClass::Slow {
                format!(
                    "\"{}\" is too large for this route. Use an IP route instead.",
                    big.path
                )
            } else {
                format!("\"{}\" exceeds the file size limit.", big.path)
            };
            out.push(notice("file_too_large", &msg));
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
        let top = top_level(&entries);
        let names: Vec<String> = top.iter().map(|(_, n)| n.clone()).collect();
        let label = label_of(&names);
        let preview = {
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
        if crate::proto::encode(&preview).len() > crate::proto::MAX_MSG_BYTES {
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
        let msg = {
            let x = self.xfers.get_mut(&offer).expect("ada");
            x.total = file_total(&entries);
            x.top = top;
            x.label = label;
            x.entries = entries;
            x.hashes = hashes;
            x.phase = Phase::Offered;
            x.deadline = Some(now + ANSWER_TIMEOUT);
            offer_msg(x)
        };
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
                && x.purpose == Purpose::Drop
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
