//! Kelayakan sumber, tujuan, kemampuan dan izin setiap ruas sinkronisasi.

use super::*;

pub(super) fn missing_permission(
    sender: Perms,
    receiver: Perms,
    files: bool,
) -> Option<&'static str> {
    if !sender.clip_read {
        Some("The sending device needs clipboard read permission")
    } else if !receiver.clip_write {
        Some("The receiving device needs clipboard write permission")
    } else if files && !sender.files_send {
        Some("The sending device needs permission to send files")
    } else if files && !receiver.files_receive {
        Some("The receiving device needs permission to receive files")
    } else {
        None
    }
}

pub(super) fn kind_matches(kind: ClipKind, caps: Caps) -> bool {
    match kind {
        ClipKind::Text { .. } => caps.contains(Caps::CLIP_TEXT),
        ClipKind::Files { .. } => caps.contains(Caps::CLIP_FILES),
    }
}

pub(super) fn local_kind_ok(kind: ClipKind, caps: ClipCaps) -> bool {
    match kind {
        ClipKind::Text { .. } => caps.text,
        ClipKind::Files { .. } => caps.files,
    }
}

impl ClipSync {
    pub(super) fn is_hub(&self) -> bool {
        self.peers.values().any(|p| p.info.role == Role::Target)
    }

    pub(super) fn focus_dest(&self) -> Option<Endpoint> {
        match &self.focus {
            FocusView::Local => Some(Endpoint::Local),
            FocusView::Peer(p) => Some(Endpoint::Peer(*p)),
            FocusView::Broadcast { .. } => None,
        }
    }

    pub(super) fn source_leg_ok(&self, s: DeviceId) -> bool {
        self.peers.get(&s).is_some_and(|p| {
            (p.info.role == Role::Target || p.info.caps.contains(Caps::CLIP_MESH))
                && missing_permission(p.info.theirs, p.info.mine, false).is_none()
        })
    }

    pub(super) fn dest_leg_ok(&self, d: Endpoint) -> bool {
        match d {
            Endpoint::Local => true,
            Endpoint::Peer(p) => self.peers.get(&p).is_some_and(|p| {
                (p.info.role == Role::Target || p.info.caps.contains(Caps::CLIP_MESH))
                    && missing_permission(p.info.mine, p.info.theirs, false).is_none()
            }),
        }
    }

    pub(super) fn dest_supports(&self, kind: ClipKind, d: Endpoint) -> bool {
        match d {
            Endpoint::Local => local_kind_ok(kind, self.caps),
            Endpoint::Peer(p) => self
                .peers
                .get(&p)
                .is_some_and(|p| kind_matches(kind, p.info.caps)),
        }
    }

    pub(super) fn job_valid(&self, job: &Job, latest: &Latest) -> bool {
        if self.paused || job.dest() == latest.source {
            return false;
        }
        if let Endpoint::Peer(s) = latest.source {
            if !self.source_leg_ok(s) {
                return false;
            }
        }
        if !self.dest_leg_ok(job.dest()) || !self.dest_supports(latest.kind, job.dest()) {
            return false;
        }
        job.explicit() || self.focus_dest() == Some(job.dest())
    }

    pub(super) fn check_route(&mut self, latest: Latest, dest: Endpoint) -> Result<(), SendError> {
        let files = matches!(latest.kind, ClipKind::Files { .. });
        for (leg, send) in [(latest.source, false), (dest, true)] {
            if let Endpoint::Peer(peer) = leg {
                let p = &self.peers.get(&peer).ok_or(SendError::UnknownPeer)?.info;
                let (a, b) = if send {
                    (p.mine, p.theirs)
                } else {
                    (p.theirs, p.mine)
                };
                if let Some(reason) = missing_permission(a, b, files) {
                    self.permission_issue = Some(PermissionIssue {
                        source: latest.source,
                        generation: latest.session,
                        version: latest.version,
                        dest,
                        dest_generation: self.generation(dest),
                        files,
                        reason,
                    });
                    return Err(SendError::Permission);
                }
            }
        }
        Ok(())
    }
}
