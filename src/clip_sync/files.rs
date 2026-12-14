//! Staging, kemajuan dan hasil penawaran berkas clipboard per generasi sesi.

use super::*;

impl ClipSync {
    pub(super) fn generation(&self, endpoint: Endpoint) -> u64 {
        match endpoint {
            Endpoint::Local => 0,
            Endpoint::Peer(p) => self.peers[&p].info.session,
        }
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
        let pending = self.jobs.iter().enumerate().find_map(|(pos, job)| {
            let (file, started) = job.file()?;
            (file.dst == dst).then_some((pos, *file, started))
        });
        let (Some(l), Some((pos, file, started))) = (valid_latest, pending) else {
            out.push(Output::CancelFiles {
                peer: cancel_peer,
                offer,
            });
            return out;
        };
        let job = self.jobs.remove(pos);
        if !self.job_valid(&job, &l)
            || env.now.saturating_duration_since(started) >= FILE_IDLE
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
                    explicit: file.explicit,
                    payload: ClipPayload::Files { offer },
                };
                self.send(&mut out, d, msg);
                self.outstanding.push(Outstanding {
                    file,
                    #[cfg(feature = "net")]
                    clock: FileClock::new(started),
                    dest: d,
                    out_version: v,
                    offer,
                    explicit: file.explicit,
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
                    explicit: file.explicit,
                    payload: Payload::Files(offer),
                };
                match self.prepare(o, env.token, &mut out) {
                    Ok(prepared) => {
                        self.drain(&mut out);
                        self.staging.push(Staging {
                            key: FileKey::Job(file.id, offer),
                            #[cfg(feature = "net")]
                            clock: FileClock::new(started),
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
