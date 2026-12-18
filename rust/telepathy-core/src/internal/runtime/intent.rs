use crate::internal::Result;
use crate::internal::call::slot::{CallSlot, CallSlotSnapshot, CallSlotState};
use crate::internal::directory::DirectoryHandle;
use crate::internal::error::ErrorKind;
use crate::types::{Contact, NetworkConfig};
use iroh::{PublicKey, SecretKey};
use std::future::pending;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::Duration;
use tokio::select;
use tokio::sync::{Mutex, Notify, RwLock, mpsc::Sender};
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::warn;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

/// Maximum facade wait for the manager to apply a requested runtime revision.
const START_SESSION_RUNTIME_TIMEOUT: Duration = Duration::from_secs(30);

/// Desired runtime and the manager's revision-specific readiness, shared by one handle.
#[derive(Default)]
pub(crate) struct RuntimeIntent {
    /// The current iroh secret key
    identity: RwLock<Option<SecretKey>>,

    pub(crate) stop_manager: CancellationToken,
    manager_started: AtomicBool,

    /// Runtime configuration the manager is converging toward.
    desired_runtime: StdMutex<DesiredRuntime>,

    runtime_applied: Notify,

    /// Serializes public session starts with identity-switch installation.
    pub(crate) identity_session_gate: Arc<Mutex<()>>,

    /// Network configuration for p2p connections
    pub(super) network_config: NetworkConfig,
}

impl RuntimeIntent {
    pub(crate) fn new(network_config: &NetworkConfig) -> Self {
        Self {
            network_config: network_config.clone(),
            ..Self::default()
        }
    }
}

/// Immutable runtime target captured by one manager generation.
#[derive(Clone)]
pub(crate) struct RuntimeSnapshot {
    pub(crate) identity: Option<SecretKey>,
    pub(crate) contacts: Vec<Contact>,
    pub(crate) revision: u64,
    pub(crate) cancellation: CancellationToken,
}

pub(crate) type DialQueue = Sender<(PublicKey, u64)>;

/// A ready iteration's dial queue and session directory. The queue itself
/// identifies the iteration: retrying the same revision publishes a different
/// queue, so a blocked submission cannot follow it.
#[derive(Clone)]
pub(crate) struct ReadyRuntime {
    pub(crate) queue: DialQueue,
    pub(crate) directory: DirectoryHandle,
}

pub(crate) enum RuntimeReadiness {
    Ready(ReadyRuntime),
    Cancelled,
}

enum Readiness {
    Pending,
    Ready(ReadyRuntime),
    Failed,
}

/// Latest requested runtime. Replacing it cancels obsolete manager setup.
struct DesiredRuntime {
    snapshot: RuntimeSnapshot,
    readiness: Readiness,
}

impl DesiredRuntime {
    fn ready(&self) -> Option<&ReadyRuntime> {
        match &self.readiness {
            Readiness::Ready(ready) => Some(ready),
            _ => None,
        }
    }

    fn queue(&self) -> Option<&DialQueue> {
        self.ready().map(|ready| &ready.queue)
    }

    fn check_queue(&self, queue: &DialQueue) -> Result<()> {
        if queue.is_closed() || !self.queue().is_some_and(|live| live.same_channel(queue)) {
            return Err(ErrorKind::RuntimeNotReady.into());
        }
        Ok(())
    }
}

impl Default for DesiredRuntime {
    fn default() -> Self {
        Self {
            readiness: Readiness::Pending,
            snapshot: RuntimeSnapshot {
                identity: None,
                contacts: Vec::new(),
                revision: 0,
                cancellation: CancellationToken::new(),
            },
        }
    }
}

impl RuntimeIntent {
    /// Claims the one manager spawn for this handle.
    pub(super) fn mark_manager_started(&self) -> bool {
        !self.manager_started.swap(true, Ordering::Relaxed)
    }

    pub(super) fn require_manager_started(&self) -> Result<()> {
        if self.manager_started.load(Ordering::Relaxed) {
            Ok(())
        } else {
            Err(ErrorKind::RuntimeNotReady.into())
        }
    }

    fn desired(&self) -> Result<MutexGuard<'_, DesiredRuntime>> {
        self.desired_runtime
            .lock()
            .map_err(|_| ErrorKind::Poison("desired runtime mutex poisoned").into())
    }

    fn desired_infallible(&self) -> MutexGuard<'_, DesiredRuntime> {
        self.desired_runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn desired_runtime(&self) -> Result<RuntimeSnapshot> {
        Ok(self.desired()?.snapshot.clone())
    }

    pub(super) fn revision(&self) -> Result<u64> {
        Ok(self.desired()?.snapshot.revision)
    }

    // Replacing a revision and invalidating its queue are one transition.
    // Restart and removal must not write back a stale copy of the contacts.
    fn advance(&self, runtime: &mut DesiredRuntime) -> u64 {
        runtime.snapshot.cancellation.cancel();
        runtime.snapshot.cancellation = CancellationToken::new();
        runtime.snapshot.revision = runtime.snapshot.revision.wrapping_add(1);
        runtime.readiness = Readiness::Pending;
        self.runtime_applied.notify_waiters();
        runtime.snapshot.revision
    }

    fn replace_desired_runtime_infallible(
        &self,
        identity: SecretKey,
        contacts: Vec<Contact>,
    ) -> u64 {
        let mut runtime = self.desired_infallible();
        runtime.snapshot.identity = Some(identity);
        runtime.snapshot.contacts = contacts;
        self.advance(&mut runtime)
    }

    pub(super) fn restart_desired_runtime_infallible(&self) -> u64 {
        let mut runtime = self.desired_infallible();
        if runtime.snapshot.identity.is_some() {
            self.advance(&mut runtime);
        }
        runtime.snapshot.revision
    }

    pub(crate) fn remove_desired_contact_infallible(&self, peer: PublicKey) {
        let mut runtime = self.desired_infallible();
        if runtime.snapshot.identity.is_some() {
            let contacts = &mut runtime.snapshot.contacts;
            let previous = contacts.len();
            contacts.retain(|contact| contact.peer_id != peer);
            if contacts.len() != previous {
                self.advance(&mut runtime);
            }
        }
    }

    pub(super) async fn record_start(
        &self,
        contact: &Contact,
    ) -> Result<(u64, CancellationToken, Option<ReadyRuntime>)> {
        // A request already waiting behind a prepared switch must not add
        // the old identity's contact to the replacement when the gate opens.
        let (expected, superseded, original_queue) = {
            let runtime = self.desired()?;
            (
                runtime.snapshot.revision,
                runtime.snapshot.cancellation.clone(),
                runtime.ready().cloned(),
            )
        };
        let _gate = select! {
            biased;
            _ = superseded.cancelled() => return Err(ErrorKind::RuntimeSuperseded.into()),
            _ = self.stop_manager.cancelled() => return Err(ErrorKind::RuntimeNotReady.into()),
            gate = self.identity_session_gate.lock() => gate,
        };
        let mut runtime = self.desired()?;
        if runtime.snapshot.revision != expected {
            return Err(ErrorKind::RuntimeSuperseded.into());
        }
        if let Some(original) = original_queue.as_ref() {
            runtime.check_queue(&original.queue)?;
        }
        let contacts = &mut runtime.snapshot.contacts;
        if !contacts
            .iter()
            .any(|existing| existing.peer_id == contact.peer_id)
        {
            contacts.push(contact.clone());
        }
        Ok((expected, superseded, runtime.ready().cloned()))
    }

    pub(super) fn mark_runtime_applied(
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

    pub(super) fn withdraw(&self) {
        // Iterations run serially. A replacement revision is already pending.
        self.desired_infallible().readiness = Readiness::Pending;
    }

    pub(super) fn mark_runtime_setup_failed(&self, revision: u64) -> Result<()> {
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

    async fn wait_for_runtime_applied(&self, revision: u64) -> Result<ReadyRuntime> {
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

    /// Keep the revision lock through attempt registration and permit use.
    /// A concurrent stop, contact removal or retry cannot drain between them.
    pub(crate) fn submit_if_current(
        &self,
        revision: u64,
        queue: &DialQueue,
        submit: impl FnOnce(),
    ) -> Result<()> {
        let runtime = self.desired()?;
        if runtime.snapshot.revision != revision {
            return Err(ErrorKind::RuntimeSuperseded.into());
        }
        if self.stop_manager.is_cancelled() {
            return Err(ErrorKind::RuntimeNotReady.into());
        }
        runtime.check_queue(queue)?;
        submit();
        Ok(())
    }
}

/// Exact call-slot ownership held between prepare and commit.
struct PreparedSwitchLease {
    slot: CallSlot,
    snapshot: CallSlotSnapshot,
}

impl PreparedSwitchLease {
    fn acquire(slot: &CallSlot) -> Result<Self> {
        let snapshot = slot
            .try_acquire_with_snapshot(CallSlotState::IdentitySwitch)?
            .ok_or(ErrorKind::ManagerRestartDuringCall)?;
        Ok(Self {
            slot: slot.clone(),
            snapshot,
        })
    }
}

impl Drop for PreparedSwitchLease {
    fn drop(&mut self) {
        if let Err(error) = self.slot.release_if_match(self.snapshot) {
            warn!(event = "prepared_identity_switch_lease_release_failed", error = %error);
        }
    }
}

/// Validated target plus its exact prepared-switch lease.
pub struct PreparedIdentitySwitch {
    identity: SecretKey,
    contacts: Vec<Contact>,
    runtime: Arc<RuntimeIntent>,
    _session_gate: tokio::sync::OwnedMutexGuard<()>,
    _lease: PreparedSwitchLease,
}

impl RuntimeIntent {
    pub(crate) async fn peer_id(&self) -> PublicKey {
        if let Some(keypair) = self.identity.read().await.as_ref() {
            keypair.public()
        } else {
            SecretKey::generate().public()
        }
    }

    pub(crate) async fn set_identity(&self, identity: SecretKey) {
        self.set_current_identity(identity.clone()).await;
        let mut runtime = self.desired_infallible();
        runtime.snapshot.identity = Some(identity);
        self.advance(&mut runtime);
    }

    pub(crate) async fn set_current_identity(&self, identity: SecretKey) {
        *self.identity.write().await = Some(identity);
    }

    pub(crate) async fn prepare_switch(
        self: &Arc<Self>,
        slot: &CallSlot,
        identity: SecretKey,
        contacts: Vec<Contact>,
    ) -> Result<PreparedIdentitySwitch> {
        let session_gate = self.identity_session_gate.clone().lock_owned().await;
        let lease = PreparedSwitchLease::acquire(slot)?;
        Ok(PreparedIdentitySwitch {
            identity,
            contacts,
            runtime: Arc::clone(self),
            _session_gate: session_gate,
            _lease: lease,
        })
    }
}

impl PreparedIdentitySwitch {
    pub async fn commit(self) -> Result<()> {
        self.runtime.require_manager_started()?;
        let revision = self
            .runtime
            .replace_desired_runtime_infallible(self.identity, self.contacts);
        self.runtime
            .await_runtime_applied(Some(revision), None)
            .await
            .map(drop)
    }
}

#[cfg(test)]
mod prepared_switch_tests {
    use super::{CallSlot, CallSlotState, PreparedSwitchLease, RuntimeIntent};
    use crate::internal::error::ErrorKind;
    use crate::types::Contact;
    use iroh::SecretKey;
    use std::sync::Arc;
    use std::time::Duration;

    #[tokio::test]
    async fn refused_switch_before_first_start_preserves_desired_runtime() {
        let runtime = Arc::new(RuntimeIntent::default());
        let slot = CallSlot::default();
        let origin = SecretKey::generate();
        let saved_contact = Contact::new(
            "Rosa Park".into(),
            SecretKey::generate().public().to_string(),
        )
        .unwrap();
        let revision =
            runtime.replace_desired_runtime_infallible(origin.clone(), vec![saved_contact.clone()]);
        let new_contact = Contact::new(
            "Marisol Díaz".into(),
            SecretKey::generate().public().to_string(),
        )
        .unwrap();
        let prepared = runtime
            .prepare_switch(&slot, SecretKey::generate(), vec![new_contact])
            .await
            .unwrap();

        let outcome = tokio::time::timeout(Duration::from_secs(2), prepared.commit()).await;
        let desired = runtime.desired_runtime().unwrap();
        assert_eq!(
            desired.revision, revision,
            "BUG facade-2: commit advanced the desired revision before refusing"
        );
        assert_eq!(desired.identity.unwrap().public(), origin.public());
        assert_eq!(desired.contacts.len(), 1);
        assert_eq!(desired.contacts[0].peer_id, saved_contact.peer_id);
        assert!(matches!(
            outcome.expect("commit must return promptly"),
            Err(error) if matches!(error.kind, ErrorKind::RuntimeNotReady)
        ));
    }

    #[test]
    fn dropped_lease_releases_only_its_exact_slot_generation() {
        let slot = CallSlot::default();
        match PreparedSwitchLease::acquire(&slot) {
            Ok(lease) => {
                let stale_snapshot = lease.snapshot;
                drop(lease);
                match slot.try_acquire_with_snapshot(CallSlotState::AudioTest) {
                    Ok(Some(_)) => {}
                    Ok(None) => panic!("new owner could not acquire released slot"),
                    Err(error) => panic!("new slot acquisition failed: {error}"),
                }
                match slot.release_if_match(stale_snapshot) {
                    Ok(released) => assert!(!released),
                    Err(error) => panic!("stale lease release failed: {error}"),
                }
            }
            Err(error) => panic!("lease acquisition failed: {error}"),
        }
        assert_eq!(slot.current(), CallSlotState::AudioTest);
    }

    #[tokio::test]
    async fn readiness_rejects_stale_revisions_and_queues_from_same_revision_retries() {
        let state = RuntimeIntent::new(&Default::default());
        let directory = || {
            crate::internal::directory::DirectoryHandle::new(
                CallSlot::default(),
                Default::default(),
            )
            .0
        };
        let first = state.replace_desired_runtime_infallible(SecretKey::generate(), Vec::new());
        let (old, _old_receiver) = tokio::sync::mpsc::channel(8);
        assert!(
            state
                .mark_runtime_applied(first, old.clone(), directory())
                .unwrap()
        );
        let captured = state.wait_for_runtime_applied(first).await.unwrap();
        assert!(captured.queue.same_channel(&old));

        // A prepared switch can keep the gate busy through a worker failure
        // and retry. Even an open sender from the retired iteration is stale.
        let gate = state.identity_session_gate.lock().await;
        let contact = crate::types::Contact::new(
            "Rosa Park".into(),
            SecretKey::generate().public().to_string(),
        )
        .unwrap();
        let mut start = std::pin::pin!(state.record_start(&contact));
        tokio::select! {
            biased;
            _ = &mut start => panic!("a prepared switch must exclude contact registration"),
            _ = std::future::ready(()) => {}
        }
        state.withdraw();
        let (retry, _receiver) = tokio::sync::mpsc::channel(8);
        assert!(
            state
                .mark_runtime_applied(first, retry.clone(), directory())
                .unwrap()
        );
        drop(gate);
        assert!(matches!(
            start.await.err().expect("a stale start must fail").kind,
            super::ErrorKind::RuntimeNotReady
        ));
        assert!(state.desired_runtime().unwrap().contacts.is_empty());

        let mut submissions = 0;
        let stale = state.submit_if_current(first, &captured.queue, || submissions += 1);
        assert!(matches!(
            stale.unwrap_err().kind,
            super::ErrorKind::RuntimeNotReady
        ));
        state
            .submit_if_current(first, &retry, || submissions += 1)
            .unwrap();
        assert_eq!(submissions, 1);

        let next = state.replace_desired_runtime_infallible(SecretKey::generate(), Vec::new());
        assert_ne!(first, next);
        assert!(!state.mark_runtime_applied(first, old, directory()).unwrap());
        let stale = state
            .wait_for_runtime_applied(first)
            .await
            .err()
            .expect("stale readiness must fail");
        assert!(matches!(stale.kind, super::ErrorKind::RuntimeSuperseded));
        let (current, _receiver) = tokio::sync::mpsc::channel(8);
        assert!(
            state
                .mark_runtime_applied(next, current.clone(), directory())
                .unwrap()
        );
        assert!(
            state
                .wait_for_runtime_applied(next)
                .await
                .unwrap()
                .queue
                .same_channel(&current)
        );
    }
}
