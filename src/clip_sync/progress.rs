//! Progres transfer clipboard yang dilaporkan engine jaringan. Pengukur
//! waktu dimulai saat berkas diminta, meski penawaran datang belakangan.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileProgress {
    Preparing { entries: u32, bytes: u64 },
    Manifest,
    TransferDone,
}

#[derive(Clone, Copy)]
pub(super) struct FileClock {
    start: Instant,
    last: Instant,
    phase: FileProgress,
}

impl FileClock {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            start: now,
            last: now,
            phase: FileProgress::Preparing {
                entries: 0,
                bytes: 0,
            },
        }
    }

    fn expired(&self, now: Instant) -> bool {
        match self.phase {
            FileProgress::Manifest => false, // TransferManager owns the data timer.
            phase => {
                now.saturating_duration_since(self.last) >= FILE_IDLE
                    || (matches!(phase, FileProgress::Preparing { .. })
                        && now.saturating_duration_since(self.start)
                            >= Duration::from_secs(24 * 3600))
            }
        }
    }

    fn advance(&mut self, next: FileProgress, now: Instant) -> bool {
        if self.expired(now) {
            return false;
        }
        let valid = match (self.phase, next) {
            (
                FileProgress::Preparing {
                    entries: a,
                    bytes: b,
                },
                FileProgress::Preparing { entries, bytes },
            ) => {
                bytes <= crate::transfer_manifest::MAX_TOTAL_BYTES
                    && entries as usize <= crate::proto::MAX_TRANSFER_ENTRIES
                    && entries >= a
                    && bytes >= b
                    && (entries > a || bytes > b)
            }
            (FileProgress::Preparing { .. }, FileProgress::Manifest)
            | (FileProgress::Manifest, FileProgress::TransferDone) => true,
            _ => false,
        };
        if valid {
            self.phase = next;
            self.last = now;
        }
        valid
    }
}

impl Staging {
    fn peer_endpoint_matches(
        &self,
        leg: Endpoint,
        generation: u64,
        peers: &BTreeMap<DeviceId, PeerState>,
    ) -> bool {
        leg == Endpoint::Peer(self.peer)
            && peers
                .get(&self.peer)
                .is_some_and(|p| p.info.session == generation)
    }
}

impl ClipSync {
    pub(crate) fn waiting_file(&self, dst: Endpoint) -> Option<FileJob> {
        self.jobs
            .iter()
            .find(|j| j.dest() == dst)?
            .file()
            .map(|(file, _)| *file)
    }

    pub(crate) fn waiting_id(&self, id: u64) -> Option<FileJob> {
        self.jobs
            .iter()
            .filter_map(Job::file)
            .map(|(file, _)| *file)
            .find(|job| job.id == id)
    }

    pub(crate) fn fail_start(&mut self, id: u64) -> Vec<Output> {
        let Some(pos) = self
            .jobs
            .iter()
            .position(|j| j.file().is_some_and(|(f, _)| f.id == id))
        else {
            return vec![];
        };
        self.jobs.remove(pos);
        if self.visible_file_job == Some(id) {
            self.visible_file_job = None;
            vec![Output::Status(ClipboardStatus::Failed)]
        } else {
            vec![]
        }
    }

    pub(crate) fn file_progress(
        &mut self,
        key: FileKey,
        leg: Endpoint,
        generation: u64,
        next: FileProgress,
        now: Instant,
    ) -> bool {
        if let Some(o) = self.outstanding.iter_mut().find(|o| {
            key == FileKey::Job(o.file.id, o.offer)
                && leg == Endpoint::Peer(o.dest)
                && generation == o.file.dst_generation
        }) {
            return o.clock.advance(next, now);
        }
        self.staging
            .iter_mut()
            .find(|s| s.key == key && s.peer_endpoint_matches(leg, generation, &self.peers))
            .is_some_and(|s| s.clock.advance(next, now))
    }

    pub(crate) fn staging_key(
        &self,
        peer: DeviceId,
        generation: u64,
        offer: OfferId,
    ) -> Option<FileKey> {
        self.staging
            .iter()
            .find(|s| {
                s.offer == offer
                    && s.peer_endpoint_matches(Endpoint::Peer(peer), generation, &self.peers)
            })
            .map(|s| s.key)
    }

    pub(crate) fn staging_offer(
        &self,
        key: FileKey,
        leg: Endpoint,
        generation: u64,
    ) -> Option<(DeviceId, OfferId)> {
        self.staging
            .iter()
            .find(|s| s.key == key && s.peer_endpoint_matches(leg, generation, &self.peers))
            .map(|s| (s.peer, s.offer))
    }

    pub(crate) fn file_terminal(
        &mut self,
        key: FileKey,
        leg: Endpoint,
        generation: u64,
        env: Env,
    ) -> Vec<Output> {
        if let Some(pos) = self.outstanding.iter().position(|o| {
            key == FileKey::Job(o.file.id, o.offer)
                && ((o.file.source == leg && o.file.source_generation == generation)
                    || (o.file.dst == leg && o.file.dst_generation == generation))
        }) {
            let o = self.outstanding.remove(pos);
            let mut out = vec![Output::CancelFiles {
                peer: Endpoint::Peer(o.dest),
                offer: o.offer,
            }];
            if self.pending_matches(o.dest, o.out_version) {
                self.pending_result = None;
                out.push(Output::Status(ClipboardStatus::Failed));
            }
            return out;
        }
        if let Some((peer, offer)) = self.staging_offer(key, leg, generation) {
            let mut out = self.files_failed(peer, offer, env);
            out.push(Output::CancelFiles {
                peer: Endpoint::Peer(peer),
                offer,
            });
            return out;
        }
        if let Some(inf) = self.retry.take_if(|i| {
            i.file_key == Some(key)
                && leg == Endpoint::Peer(i.publication.source)
                && generation == i.publication.session
        }) {
            let mut out = Vec::new();
            if self.inflight_live(&inf.publication) {
                let current =
                    inf.publication.expect_token == env.token && inf.local_gen == self.local_gen;
                self.fail_inflight(inf, current, &mut out);
            }
            return out;
        }
        vec![]
    }

    pub(crate) fn expire_files(&mut self, env: Env) -> Vec<Output> {
        let waiting: Vec<_> = self
            .jobs
            .iter()
            .filter_map(Job::file)
            .filter(|(_, started)| env.now.saturating_duration_since(*started) >= FILE_IDLE)
            .map(|(file, _)| file.id)
            .collect();
        let mut out = Vec::new();
        for id in waiting {
            out.extend(self.fail_start(id));
        }
        let mut expired: Vec<_> = self
            .outstanding
            .iter()
            .filter(|o| o.clock.expired(env.now))
            .map(|o| {
                (
                    FileKey::Job(o.file.id, o.offer),
                    Endpoint::Peer(o.dest),
                    o.file.dst_generation,
                )
            })
            .collect();
        expired.extend(
            self.staging
                .iter()
                .filter(|s| s.clock.expired(env.now))
                .filter_map(|s| {
                    Some((
                        s.key,
                        Endpoint::Peer(s.peer),
                        self.peers.get(&s.peer)?.info.session,
                    ))
                }),
        );
        for (key, leg, generation) in expired {
            out.extend(self.file_terminal(key, leg, generation, env));
        }
        out
    }
}
