use super::{PublishAction, PublishOutcome, ReceivePosition};
use crate::transfer_manifest::ValidatedManifest;
use std::{io, path::Path};

pub(super) fn ensure_private_dir(_: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Receiving requires a platform with a supported exclusive rename operation.
pub struct Receiver {
    _private: (),
}

impl Receiver {
    pub(crate) fn begin_with_progress(
        _: &Path,
        _: ValidatedManifest,
        _: Vec<[u8; 32]>,
        _: u64,
        _: impl FnOnce(&str, &dyn Fn() -> io::Result<super::StageIdentity>) -> io::Result<()>,
        _: impl FnMut(u32) -> io::Result<()>,
    ) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn begin_recorded(
        _: &Path,
        _: ValidatedManifest,
        _: Vec<[u8; 32]>,
        _: u64,
        _: impl FnOnce(&str, &dyn Fn() -> io::Result<super::StageIdentity>) -> io::Result<()>,
    ) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn begin(_: &Path, _: ValidatedManifest, _: Vec<[u8; 32]>, _: u64) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn position(&self) -> Option<ReceivePosition> {
        None
    }

    pub fn is_complete(&self) -> bool {
        false
    }

    pub fn write_chunk(&mut self, _: ReceivePosition, _: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn publish(&mut self, _: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn cancel(self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn top_level(&self) -> Vec<(u32, String)> {
        Vec::new()
    }

    pub fn pending(&self) -> Vec<u32> {
        Vec::new()
    }

    pub fn outcomes(&self) -> Vec<(u32, PublishOutcome)> {
        Vec::new()
    }

    #[cfg(feature = "net")]
    pub(crate) fn publish_with_progress(
        &mut self,
        actions: &[(u32, PublishAction)],
        authorize: impl FnMut() -> io::Result<()>,
        _: impl FnMut(u32),
    ) -> io::Result<Vec<(u32, PublishOutcome)>> {
        self.publish_entries(actions, authorize)
    }

    pub fn publish_entries(
        &mut self,
        _: &[(u32, PublishAction)],
        _: impl FnMut() -> io::Result<()>,
    ) -> io::Result<Vec<(u32, PublishOutcome)>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
