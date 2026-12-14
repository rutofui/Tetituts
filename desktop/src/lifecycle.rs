//! Izin dari aktor untuk memulai ulang aplikasi atau memasang pembaruan.

use crate::ipc::unavailable;
use std::time::Duration;
use tetituts::engine::api::{EngineCommand, EngineError, EngineHandle, Reply};

/// Release exactly the epoch we acquired if an operation is abandoned.
/// Successful shutdown consumes the permit and leaves no actor to release.
#[must_use]
pub(crate) struct LifecyclePermit {
    engine: EngineHandle,
    epoch: u64,
    active: bool,
}

impl LifecyclePermit {
    pub(crate) fn acquire(engine: &EngineHandle) -> Result<Self, EngineError> {
        match engine.call_timeout(EngineCommand::AcquireLifecycle, Duration::from_secs(4))? {
            Reply::LifecyclePermit { epoch } => Ok(Self {
                engine: engine.clone(),
                epoch,
                active: true,
            }),
            _ => Err(unavailable(
                "The engine did not confirm permission to restart.",
            )),
        }
    }

    fn complete(
        &mut self,
        cmd: EngineCommand,
        timeout: Duration,
        missing: &str,
    ) -> Result<(), EngineError> {
        match self.engine.call_timeout(cmd, timeout)? {
            Reply::Done => {
                self.active = false;
                Ok(())
            }
            _ => Err(unavailable(missing)),
        }
    }

    fn release(&mut self) -> Result<(), EngineError> {
        self.complete(
            EngineCommand::ReleaseLifecycle(self.epoch),
            Duration::from_secs(2),
            "The engine did not confirm the end of the update check.",
        )
    }

    /// Drop the probe before network I/O. Installation needs a fresh permit.
    pub(crate) fn probe(engine: &EngineHandle) -> Result<(), EngineError> {
        Self::acquire(engine)?.release()
    }

    pub(crate) fn shutdown(mut self) -> Result<(), EngineError> {
        self.complete(
            EngineCommand::ShutdownLifecycle(self.epoch),
            Duration::from_secs(8),
            "The engine did not confirm a complete shutdown.",
        )
    }
}

impl Drop for LifecyclePermit {
    fn drop(&mut self) {
        if self.active {
            let _ = self.release();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::Harness;
    use EngineCommand::{AcquireLifecycle, ReleaseLifecycle, ShutdownLifecycle};

    #[test]
    fn shutdown_consumes_the_permit_only_after_confirmation() {
        for confirmed in [false, true] {
            let h = Harness::with_reply(move |cmd| match cmd {
                AcquireLifecycle => Ok(Reply::LifecyclePermit { epoch: 8 }),
                ShutdownLifecycle(_) if !confirmed => Ok(Reply::Count { count: 0 }),
                _ => Ok(Reply::Done),
            });
            let permit = LifecyclePermit::acquire(&h.rt().engine).unwrap();
            assert_eq!(permit.shutdown().is_ok(), confirmed);
            let mut expected = vec![AcquireLifecycle, ShutdownLifecycle(8)];
            if !confirmed {
                expected.push(ReleaseLifecycle(8));
            }
            assert_eq!(h.sent(), expected);
        }
    }
}
