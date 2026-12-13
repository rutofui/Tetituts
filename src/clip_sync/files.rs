//! Staging, kemajuan dan hasil penawaran berkas clipboard per generasi sesi.

use super::*;

impl ClipSync {
    pub(super) fn generation(&self, endpoint: Endpoint) -> u64 {
        match endpoint {
            Endpoint::Local => 0,
            Endpoint::Peer(p) => self.peers[&p].info.session,
        }
    }

    pub(crate) fn waiting_file(&self, dst: Endpoint) -> Option<FileJob> {
        self.jobs
            .iter()
            .find(|j| j.dest == dst)?
            .file
            .map(|(job, _)| job)
    }

    pub(crate) fn waiting_id(&self, id: u64) -> Option<FileJob> {
        self.jobs
            .iter()
            .filter_map(|j| j.file)
            .map(|(job, _)| job)
            .find(|job| job.id == id)
    }

    pub(crate) fn fail_start(&mut self, id: u64) -> Vec<Output> {
        let Some(pos) = self
            .jobs
            .iter()
            .position(|j| j.file.is_some_and(|(f, _)| f.id == id))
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
        if let Some(s) = self
            .staging
            .iter()
            .find(|s| s.key == key && s.peer_endpoint_matches(leg, generation, &self.peers))
        {
            let (peer, offer) = (s.peer, s.offer);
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
            .filter_map(|j| j.file)
            .filter(|(_, c)| c.expired(env.now))
            .collect();
        let mut out = Vec::new();
        for (job, _) in waiting {
            out.extend(self.fail_start(job.id));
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

    /// Hub: transfer berkas siap ditawarkan (`NeedFiles` terpenuhi).
    pub fn files_offered(
        &mut self,
        dst: Endpoint,
        source: Endpoint,
        version: u64,
        offer: OfferId,
        env: Env,
    ) -> Vec<Output> {
        let mut out = Vec::new();
        let cancel_peer = match (dst, source) {
            (Endpoint::Local, s) => s,
            (d, _) => d,
        };
        let valid_latest = self
            .latest
            .filter(|l| l.source == source && l.version == version);
        let pos = self
            .jobs
            .iter()
            .position(|j| j.dest == dst && j.stage == Stage::WaitFiles);
        let (Some(l), Some(pos)) = (valid_latest, pos) else {
            out.push(Output::CancelFiles {
                peer: cancel_peer,
                offer,
            });
            return out;
        };
        let job = self.jobs.remove(pos);
        let (file, clock) = job.file.expect("WaitFiles");
        if !self.job_valid(&job, &l)
            || clock.expired(env.now)
            || file.token.is_some_and(|t| t != env.token)
        {
            if self.visible_file_job == Some(file.id) {
                self.visible_file_job = None;
                out.push(Output::Status(ClipboardStatus::Failed));
            }
            out.push(Output::CancelFiles {
                peer: cancel_peer,
                offer,
            });
            return out;
        }
        match dst {
            Endpoint::Peer(d) => {
                let v = self.next_out(d, None);
                let msg = Message::ClipOffer {
                    version: v,
                    origin: self.origin(l.source),
                    explicit: job.explicit,
                    payload: ClipPayload::Files { offer },
                };
                self.send(&mut out, d, msg);
                self.outstanding.push(Outstanding {
                    file,
                    clock,
                    dest: d,
                    out_version: v,
                    offer,
                    explicit: job.explicit,
                });
                if self.outstanding.len() > MAX_OUTSTANDING {
                    let old = self.outstanding.remove(0);
                    out.push(Output::CancelFiles {
                        peer: Endpoint::Peer(old.dest),
                        offer: old.offer,
                    });
                }
                out.push(Output::Status(ClipboardStatus::Sending));
            }
            Endpoint::Local => {
                let Endpoint::Peer(s) = l.source else {
                    out.push(Output::CancelFiles {
                        peer: cancel_peer,
                        offer,
                    });
                    return out;
                };
                let session = self
                    .peers
                    .get(&s)
                    .map(|p| p.info.session)
                    .unwrap_or(l.session);
                let o = Offer {
                    source: s,
                    session,
                    version: l.version,
                    explicit: job.explicit,
                    payload: Payload::Files(offer),
                };
                match self.prepare(o, env.token, &mut out) {
                    Ok(prepared) => {
                        self.drain(&mut out);
                        self.staging.push(Staging {
                            key: FileKey::Job(file.id, offer),
                            clock,
                            prepared,
                            peer: s,
                            offer,
                            version: l.version,
                            reply: false,
                        });
                    }
                    Err(_) => {
                        self.drain(&mut out);
                        // Ditolak (mis. basi karena isinya sudah diterapkan): jangan
                        // biarkan status "menyiapkan berkas" menggantung.
                        if self.visible_file_job == Some(file.id) {
                            self.visible_file_job = None;
                            out.push(Output::Status(ClipboardStatus::Idle));
                        }
                        out.push(Output::CancelFiles {
                            peer: Endpoint::Peer(s),
                            offer,
                        });
                    }
                }
            }
        }
        out
    }

    /// Berkas dari `from` untuk `offer` sudah tiba di staging.
    pub fn files_ready(&mut self, from: DeviceId, offer: OfferId, env: Env) -> Vec<Output> {
        let _ = env;
        let mut out = Vec::new();
        let Some(pos) = self
            .staging
            .iter()
            .position(|s| s.peer == from && s.offer == offer)
        else {
            return out;
        };
        let live = self.peers.contains_key(&from);
        let s = self.staging.remove(pos);
        if !live {
            return out;
        }
        let reply = s.reply.then_some(from);
        self.apply_prepared(s.prepared, reply, s.version, Some(s.key), &mut out);
        out
    }

    /// Transfer berkas dari `from` untuk `offer` gagal/dibatalkan sebelum siap.
    pub fn files_failed(&mut self, from: DeviceId, offer: OfferId, _env: Env) -> Vec<Output> {
        let mut out = Vec::new();
        if let Some(pos) = self
            .staging
            .iter()
            .position(|s| s.peer == from && s.offer == offer)
        {
            let live = self.peers.contains_key(&from);
            let s = self.staging.remove(pos);
            self.clip.drop_pending_files(offer);
            if live && s.reply {
                self.send(
                    &mut out,
                    from,
                    Message::ClipResult {
                        version: s.version,
                        applied: false,
                    },
                );
            }
            out.push(Output::Status(ClipboardStatus::Failed));
        }
        out
    }

    pub fn expects_files(&self, peer: DeviceId, offer: OfferId) -> bool {
        self.staging
            .iter()
            .any(|s| s.peer == peer && s.offer == offer)
    }
}
