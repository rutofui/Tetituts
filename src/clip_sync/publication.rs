//! Publikasi clipboard lokal, percobaan ulang Busy dan penyelesaian per tawaran.

use super::*;

impl ClipSync {
    pub(super) fn prepare(
        &mut self,
        offer: Offer,
        token: u64,
        out: &mut Vec<Output>,
    ) -> Result<Prepared, crate::clipboard::Reject> {
        let prepared = self.clip.prepare(offer, token)?;
        // Tawaran yang ditolak tidak membatalkan tulisan yang masih sah.
        // Hasil Busy dari penulisan lama juga bisa datang sesudah prepare ini.
        for active in &mut self.inflight {
            active.superseded = true;
        }
        if let Some(old) = self.retry.take() {
            if self.inflight_live(&old.publication) {
                self.fail_inflight(old, false, out);
            }
        }
        Ok(prepared)
    }

    /// `Clipboard::apply` lalu `Publish`; gagal -> `ClipResult` false bila `reply`.
    pub(super) fn apply_prepared(
        &mut self,
        prepared: Prepared,
        reply: Option<DeviceId>,
        version: u64,
        file_key: Option<FileKey>,
        out: &mut Vec<Output>,
    ) {
        match self.clip.apply(prepared) {
            Some(publication) => {
                self.pending_result = None;
                self.inflight.push(Inflight {
                    file_key,
                    publication: publication.clone(),
                    reply,
                    local_gen: self.local_gen,
                    busy: 0,
                    superseded: false,
                    withdrawn: false,
                });
                out.push(Output::Publish(publication));
            }
            None => {
                self.drain(out);
                if let Some(p) = reply {
                    self.send(
                        out,
                        p,
                        Message::ClipResult {
                            version,
                            applied: false,
                        },
                    );
                }
            }
        }
    }

    pub fn has_inflight_files(&self, offer: OfferId) -> bool {
        matches!(
            self.retry.as_ref().and_then(|i| i.file_key),
            Some(FileKey::Job(_, id) | FileKey::Received { offer: id, .. }) if id == offer
        )
    }

    // ------------------------------------------------------------ hasil tulis dan waktu

    pub fn publish_result(
        &mut self,
        prepared: Prepared,
        result: Result<u64, PublishFailure>,
        _env: Env,
    ) -> Vec<Output> {
        let mut out = Vec::new();
        let Some(pos) = self
            .inflight
            .iter()
            .position(|i| i.publication.prepared == prepared)
        else {
            return out;
        };
        let mut inf = self.inflight.remove(pos);
        let src = inf.publication.source;
        let live = self.inflight_live(&inf.publication);
        match result {
            Ok(token) => {
                // Kepercayaan/izin dicabut atau jeda selama tulisan berjalan:
                // lepaskan isinya dan laporkan tidak diterapkan.
                if inf.withdrawn
                    || self.paused
                    || self.revoked.contains(&src)
                    || !self.clip.is_permitted(src)
                {
                    out.push(Output::Release { token });
                    if let (true, Some(p)) = (live, inf.reply) {
                        self.send(
                            &mut out,
                            p,
                            Message::ClipResult {
                                version: inf.publication.version,
                                applied: false,
                            },
                        );
                    }
                    return out;
                }
                self.clip.published(&inf.publication, token);
                // An older write may have been waiting for a busy clipboard
                // when a newer fetch began. Carry forward only our own write.
                if let Some(fetch) = self.fetch.as_mut() {
                    if fetch.token == inf.publication.expect_token
                        && matches!(fetch.source, Endpoint::Peer(_))
                    {
                        fetch.token = token;
                    }
                }
                if !live {
                    return out;
                }
                if let Some(p) = inf.reply {
                    self.send(
                        &mut out,
                        p,
                        Message::ClipResult {
                            version: inf.publication.version,
                            applied: true,
                        },
                    );
                }
                out.push(Output::Status(ClipboardStatus::Applied));
            }
            Err(PublishFailure::Busy) if live && !inf.withdrawn && !inf.superseded => {
                inf.busy += 1;
                if inf.busy >= MAX_BUSY_RETRIES {
                    self.fail_inflight(inf, true, &mut out);
                } else {
                    self.retry = Some(inf);
                }
            }
            Err(_) if live => {
                let visible = !inf.superseded;
                self.fail_inflight(inf, visible, &mut out);
            }
            Err(_) => {}
        }
        out
    }

    /// Tarik tulisan dari `peer` (semua bila `None`). Entri yang menunggu ulang
    /// Busy tidak punya tulisan OS yang berjalan: langsung digagalkan (hub diberi
    /// `ClipResult{applied:false}` bila sesinya hidup). Entri lain ditandai
    /// `withdrawn`; hasil `Ok`-nya nanti dilepas di `publish_result`.
    pub(super) fn withdraw_inflight(&mut self, peer: Option<DeviceId>, out: &mut Vec<Output>) {
        self.withdraw_where(|i| peer.is_none_or(|d| d == i.publication.source), out);
    }

    pub(super) fn withdraw_where(
        &mut self,
        affected: impl Fn(&Inflight) -> bool,
        out: &mut Vec<Output>,
    ) {
        for active in &mut self.inflight {
            if affected(active) {
                active.withdrawn = true;
            }
        }
        if let Some(inf) = self.retry.take_if(|i| affected(i)) {
            if self.inflight_live(&inf.publication) {
                self.fail_inflight(inf, true, out);
            }
        }
    }

    pub(super) fn fail_inflight(&mut self, inf: Inflight, visible: bool, out: &mut Vec<Output>) {
        if let Some(p) = inf.reply {
            self.send(
                out,
                p,
                Message::ClipResult {
                    version: inf.publication.version,
                    applied: false,
                },
            );
        }
        if visible {
            out.push(Output::Status(ClipboardStatus::Failed));
        }
    }

    pub fn tick(&mut self, env: Env) -> Vec<Output> {
        self.tick_with_progress(env, |_, _| None)
    }

    pub(crate) fn tick_with_progress(
        &mut self,
        env: Env,
        last_part: impl FnOnce(DeviceId, u64) -> Option<Instant>,
    ) -> Vec<Output> {
        let mut out = Vec::new();
        self.expire_text_result(env.now, &mut out);
        if let Some(f) = &self.fetch {
            let elapsed = env.now.saturating_duration_since(f.since);
            let timed_out = elapsed >= MAX_FETCH_DURATION
                || (elapsed >= FETCH_TIMEOUT
                    && match f.source {
                        Endpoint::Local => true,
                        Endpoint::Peer(peer) => last_part(peer, f.version).is_none_or(|at| {
                            env.now.saturating_duration_since(at) >= FETCH_TIMEOUT
                        }),
                    });
            if timed_out {
                let v = f.version;
                let local = f.source == Endpoint::Local;
                self.fetch = None;
                if local {
                    self.waiters
                        .retain(|(wv, w)| !(*wv == v && *w == Waiter::Hub));
                }
                self.jobs.retain(|j| matches!(j, Job::Files { .. }));
                self.mesh_handled = None;
                out.push(Output::Status(if local {
                    ClipboardStatus::Failed
                } else {
                    ClipboardStatus::TimedOut
                }));
            }
        }
        if let Some(inf) = self.retry.take() {
            if self.inflight_valid(&inf) && inf.publication.expect_token == env.token {
                // Rute yang tampil kembali ke penerima lokal. Hasil atau tenggat
                // kiriman ke peer lain tidak boleh mengubah status rute ini.
                self.pending_result = None;
                out.push(Output::Publish(inf.publication.clone()));
                self.inflight.push(inf);
            } else if self.inflight_live(&inf.publication) {
                self.fail_inflight(inf, true, &mut out);
            }
        }
        out
    }

    /// Sesi sumber tulisan masih hidup (tersambung dan tidak dicabut): hanya
    /// saat itu `ClipResult`/`Status` boleh dikirim untuk tulisan ini.
    pub(super) fn inflight_live(&self, p: &Publication) -> bool {
        self.peers
            .get(&p.source)
            .is_some_and(|ps| ps.info.session == p.session)
    }

    fn inflight_valid(&self, inf: &Inflight) -> bool {
        let p = &inf.publication;
        let Some(ps) = self.peers.get(&p.source) else {
            return false;
        };
        if self.paused
            || ps.info.session != p.session
            || missing_permission(
                ps.info.theirs,
                ps.info.mine,
                matches!(p.payload, Payload::Files(_)),
            )
            .is_some()
            || self.local_gen != inf.local_gen
        {
            return false;
        }
        p.explicit
            || match self.lease {
                Some((l, LeasePurpose::Focus)) => l == p.source,
                _ => self.focus == FocusView::Local && self.is_hub(),
            }
    }
}
