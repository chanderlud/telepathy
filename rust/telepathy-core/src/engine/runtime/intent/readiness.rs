use super::RuntimeIntent;
use crate::engine::Result;
use crate::engine::directory::DirectoryHandle;
use crate::engine::error::ErrorKind;
use iroh::PublicKey;
use std::future::pending;
use std::time::Duration;
use tokio::select;
use tokio::sync::mpsc::Sender;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

/// Maximum facade wait for the manager to apply a requested runtime revision.
const START_SESSION_RUNTIME_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) type DialQueue = Sender<(PublicKey, u64)>;

impl RuntimeIntent {
    pub(in crate::engine::runtime) fn mark_runtime_applied(
        &self,
        revision: u64,
        queue: DialQueue,
        directory: DirectoryHandle,
    ) -> Result<bool> {
        let mut runtime = self.desired()?;
        if runtime.snapshot.revision != revision || self.stop_manager.is_cancelled() {
            return Ok(false);
        }
        runtime.readiness = Readiness::Ready(ReadyRuntime { queue, directory });
        self.runtime_applied.notify_waiters();
        Ok(true)
    }

    pub(in crate::engine::runtime) fn withdraw(&self) {
        // Iterations run serially. A replacement revision is already pending.
        self.desired_infallible().readiness = Readiness::Pending;
    }

    pub(in crate::engine::runtime) fn mark_runtime_setup_failed(
        &self,
        revision: u64,
    ) -> Result<()> {
        let mut runtime = self.desired()?;
        if runtime.snapshot.revision == revision {
            runtime.readiness = Readiness::Failed;
            self.runtime_applied.notify_waiters();
        }
        Ok(())
    }

    /// Waits for the specified revision, or the current revision if omitted.
    pub(crate) async fn await_runtime_applied(
        &self,
        revision: Option<u64>,
        operation: Option<&CancellationToken>,
    ) -> Result<RuntimeReadiness> {
        self.require_manager_started()?;
        let revision = match revision {
            Some(revision) => revision,
            None => self.revision()?,
        };
        let cancelled = async {
            match operation {
                Some(operation) => operation.cancelled().await,
                None => pending::<()>().await,
            }
        };
        let wait = async {
            select! {
                biased;
                _ = cancelled => Ok(RuntimeReadiness::Cancelled),
                result = self.wait_for_runtime_applied(revision) => {
                    result.map(RuntimeReadiness::Ready)
                }
            }
        };
        timeout(START_SESSION_RUNTIME_TIMEOUT, wait)
            .await
            .map_err(|_| ErrorKind::RuntimeNotReady)?
    }

    pub(super) async fn wait_for_runtime_applied(&self, revision: u64) -> Result<ReadyRuntime> {
        loop {
            let notified = self.runtime_applied.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let runtime = self.desired()?;
                if runtime.snapshot.revision != revision {
                    return Err(ErrorKind::RuntimeSuperseded.into());
                }
                if self.stop_manager.is_cancelled() {
                    return Err(ErrorKind::RuntimeManagerStopped.into());
                }
                match &runtime.readiness {
                    Readiness::Ready(ready) => return Ok(ready.clone()),
                    Readiness::Failed => return Err(ErrorKind::RuntimeSetupFailed.into()),
                    Readiness::Pending => {}
                }
            }
            select! {
                biased;
                _ = self.stop_manager.cancelled() => return Err(ErrorKind::RuntimeManagerStopped.into()),
                _ = notified => (),
            }
        }
    }
}

/// A ready iteration's dial queue and session directory. The queue identifies the
/// iteration, because a retry of the same revision publishes a different one.
#[derive(Clone)]
pub(crate) struct ReadyRuntime {
    pub(crate) queue: DialQueue,
    pub(crate) directory: DirectoryHandle,
}

pub(crate) enum RuntimeReadiness {
    Ready(ReadyRuntime),
    Cancelled,
}

pub(super) enum Readiness {
    Pending,
    Ready(ReadyRuntime),
    Failed,
}
