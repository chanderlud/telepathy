//! Handle-scoped manager startup, revision waits and endpoint supervision.
mod iteration;
#[cfg(test)]
mod tests;

use super::{
    JoinHandle, ReadyRuntime, RuntimeIntent, RuntimeSnapshot, retry::manager_retry_delay_ms,
    spawn_task,
};
use crate::internal::call::slot::CallSlot;
use crate::internal::directory::{CurrentDirectory, DirectoryHandle};
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::runtime::intent::RecordedStart;
use crate::internal::session::Sessions;
use crate::internal::{
    Result, call::slot::CallSlotState, callbacks::CoreCallbacks, error::ErrorKind,
};
use crate::types::{Contact, ManagerState};
use iteration::Iteration;
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::Mutex;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until, timeout};
use tokio_util::sync::CancellationToken;
use tracing::{Instrument, Span, error, field, info, instrument};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::{sleep_until, timeout};

const START_QUEUE_CAPACITY: usize = 8;

/// Upper bound on how long `try_start_session` will wait for the manager to
/// apply the runtime before returning `RuntimeNotReady`. Bounds the damage of
/// a stalled or panicked manager task that never calls `mark_runtime_applied`.
const START_SESSION_RUNTIME_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(crate) struct ManagerHandle {
    started: bool,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl ManagerHandle {
    #[instrument(name = "manager.spawn", skip_all)]
    pub(crate) fn start<C, H>(
        &mut self,
        sessions: &Sessions<C, H>,
        directories: &Arc<CurrentDirectory>,
    ) where
        C: CoreCallbacks + Send + Sync + 'static,
        H: AudioHost + Send + Sync + Clone + 'static,
    {
        if self.started || sessions.runtime.stop_manager.is_cancelled() {
            return;
        }
        self.started = true;
        *self.task.get_mut() = Some(spawn_task(
            Manager {
                sessions: sessions.clone(),
                directories: Arc::clone(directories),
                states: sessions.events.clone(),
            }
            .run()
            .in_current_span(),
        ));
    }

    pub(crate) async fn start_and_wait<C, H>(
        &mut self,
        sessions: &Sessions<C, H>,
        directories: &Arc<CurrentDirectory>,
    ) -> Result<()>
    where
        C: CoreCallbacks + Send + Sync + 'static,
        H: AudioHost + Send + Sync + Clone + 'static,
    {
        self.start(sessions, directories);
        let runtime = &sessions.runtime;
        runtime
            .wait_for_runtime_applied(runtime.revision()?)
            .await
            .map(drop)
    }

    pub(crate) async fn join(&self) {
        // Keep the task registered even if this waiter is dropped mid-join.
        let mut task = self.task.lock().await;
        if let Some(handle) = task.as_mut() {
            if let Err(error) = handle.await {
                error!(event = "manager_join_failed", error = %error);
            }
            *task = None;
        }
    }

    pub(crate) async fn restart(
        &self,
        runtime: &RuntimeIntent,
        call_slot: &CallSlot,
    ) -> Result<()> {
        if call_slot.current() != CallSlotState::Idle {
            return Err(ErrorKind::ManagerRestartDuringCall.into());
        }
        let revision = runtime.restart_desired_runtime_infallible();
        runtime.wait_for_runtime_applied(revision).await.map(drop)
    }

    pub(crate) async fn start_session(
        &self,
        runtime: &Arc<RuntimeIntent>,
        contact: &Contact,
    ) -> Result<()> {
        let RecordedStart {
            revision,
            peer_revision,
            superseded,
            ready,
        } = runtime.record_start(contact).await?;
        if !self.started {
            return Err(ErrorKind::RuntimeNotReady.into());
        }
        let ReadyRuntime { queue, directory } = match ready {
            Some(ready) => ready,
            None => timeout(
                START_SESSION_RUNTIME_TIMEOUT,
                runtime.wait_for_runtime_applied(revision),
            )
            .await
            .map_err(|_| ErrorKind::RuntimeNotReady)??,
        };

        let submit = async {
            let (_gate, permit) = loop {
                let permit = queue
                    .clone()
                    .reserve_owned()
                    .await
                    .map_err(|_| ErrorKind::RuntimeNotReady)?;
                if let Ok(gate) = runtime.identity_session_gate.try_lock() {
                    break (gate, permit);
                }
                // Never hold capacity while waiting for a prepared switch.
                // Once at the front of the gate queue, use available space
                // immediately so concurrent waiters don't keep overtaking us.
                drop(permit);
                let gate = runtime.identity_session_gate.lock().await;
                if let Ok(permit) = queue.clone().try_reserve_owned() {
                    break (gate, permit);
                }
            };
            directory
                .submit_start(
                    Arc::clone(runtime),
                    revision,
                    peer_revision,
                    queue.clone(),
                    permit,
                    contact.peer_id,
                )
                .await
        };
        select! {
            biased;
            _ = superseded.cancelled() => Err(ErrorKind::RuntimeSuperseded.into()),
            _ = runtime.stop_manager.cancelled() => Err(ErrorKind::RuntimeNotReady.into()),
            _ = queue.closed() => Err(ErrorKind::RuntimeNotReady.into()),
            result = submit => result,
        }
    }

    /// Waits for the current revision and returns its directory, or `None`
    /// when `operation` is cancelled first.
    pub(crate) async fn await_runtime_applied(
        &self,
        runtime: &RuntimeIntent,
        operation: &CancellationToken,
    ) -> Result<Option<DirectoryHandle>> {
        if !self.started {
            return Err(ErrorKind::RuntimeNotReady.into());
        }
        let revision = runtime.revision()?;
        let wait = async {
            select! {
                biased;
                _ = operation.cancelled() => Ok(None),
                result = runtime.wait_for_runtime_applied(revision) => {
                    result.map(|ready| Some(ready.directory))
                }
            }
        };
        timeout(START_SESSION_RUNTIME_TIMEOUT, wait)
            .await
            .unwrap_or_else(|_| Err(ErrorKind::RuntimeNotReady.into()))
    }
}

/// Supervises successive endpoint lifetimes. Only the supervisor survives a retry.
struct Manager<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    sessions: Sessions<C, H>,
    /// Where public operations find this manager's live iteration directory.
    directories: Arc<CurrentDirectory>,
    states: FrontendEvents,
}

impl<C, H> Manager<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    async fn run(self) {
        let mut retries = 0;
        loop {
            if self.sessions.runtime.stop_manager.is_cancelled() {
                break;
            }

            let last_launch = Instant::now();
            let runtime = match self.sessions.runtime.desired_runtime() {
                Ok(runtime) => runtime,
                Err(error) => {
                    error!(event = "desired_runtime_read_failed", error = %error);
                    break;
                }
            };
            let result = self.session_manager(&runtime).await;

            match result {
                Ok(()) => {
                    Span::current().record("restart_count", retries);
                    info!(event = "session_manager_exited");
                    retries = 0;
                }
                Err(error) => {
                    if let Err(mark_error) = self
                        .sessions
                        .runtime
                        .mark_runtime_setup_failed(runtime.revision)
                    {
                        error!(
                            event = "runtime_setup_failure_mark_failed",
                            error = %mark_error
                        );
                    }
                    self.states.emit(ManagerState::Failed);
                    Span::current().record("restart_count", retries);
                    error!(
                        event = "session_manager_failed",
                        retries,
                        error = %error
                    );
                    retries += 1;
                    let next_launch =
                        last_launch + Duration::from_millis(manager_retry_delay_ms(retries));
                    if next_launch > Instant::now() {
                        select! {
                            biased;
                            _ = self.sessions.runtime.stop_manager.cancelled() => break,
                            _ = runtime.cancellation.cancelled() => (),
                            _ = sleep_until(next_launch) => (),
                        }
                    }
                }
            }
        }
        // The manager's last state (normally the final `Stopped`) has been
        // handed to the frontend before the manager handle completes. This
        // does not wait for the frontend to answer it.
        self.states.flush_invocations().await;
    }

    #[instrument(name = "manager.run", skip_all, fields(manager.id = %Uuid::new_v4(), restart_count = field::Empty))]
    async fn session_manager(&self, target: &RuntimeSnapshot) -> Result<()> {
        let setup_started = Instant::now();
        let identity = target
            .identity
            .as_ref()
            .ok_or(ErrorKind::NoIdentityAvailable)?;
        let runtime = &self.sessions.runtime;
        let scope = target.cancellation.child_token();
        let Some(endpoint) = runtime
            .setup_endpoint(identity, &scope, &self.states)
            .await?
        else {
            self.states.emit(ManagerState::Stopped);
            return Ok(());
        };
        info!(
            event = "manager_endpoint_setup",
            elapsed_ms = setup_started.elapsed().as_millis() as u64
        );
        runtime.set_current_identity(identity.clone()).await;
        Iteration::new(&self.sessions, &self.directories, endpoint, scope)
            .run(target, &self.states)
            .await
    }
}
