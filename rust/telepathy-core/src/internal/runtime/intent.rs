use crate::internal::Result;
use crate::internal::call::slot::{CallSlot, CallSlotSnapshot, CallSlotState};
use crate::internal::error::ErrorKind;
use crate::types::{Contact, NetworkConfig};
use iroh::{PublicKey, SecretKey};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex as StdMutex};
use tokio::select;
use tokio::sync::{Mutex, Notify, RwLock};
use tokio_util::sync::CancellationToken;
use tracing::warn;

/// Desired runtime and the manager's revision-specific readiness, shared by one handle.
#[derive(Default)]
pub(crate) struct RuntimeIntent {
    /// The current iroh secret key
    identity: RwLock<Option<SecretKey>>,

    pub(crate) stop_manager: CancellationToken,

    /// Runtime configuration the manager is converging toward.
    desired_runtime: StdMutex<DesiredRuntime>,

    /// Revision last published by an active manager using the matching desired runtime.
    applied_runtime_revision: AtomicU64,

    failed_runtime_revision: AtomicU64,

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
            applied_runtime_revision: AtomicU64::new(u64::MAX),
            failed_runtime_revision: AtomicU64::new(u64::MAX),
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

/// Latest requested runtime. Replacing it cancels obsolete manager setup.
struct DesiredRuntime {
    snapshot: RuntimeSnapshot,
}

impl Default for DesiredRuntime {
    fn default() -> Self {
        Self {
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
    pub(crate) fn desired_runtime(&self) -> Result<RuntimeSnapshot> {
        self.desired_runtime
            .lock()
            .map(|runtime| runtime.snapshot.clone())
            .map_err(|_| ErrorKind::Poison("desired runtime mutex poisoned").into())
    }

    pub(crate) fn replace_desired_runtime_infallible(
        &self,
        identity: SecretKey,
        contacts: Vec<Contact>,
    ) -> u64 {
        let mut runtime = match self.desired_runtime.lock() {
            Ok(runtime) => runtime,
            Err(poisoned) => poisoned.into_inner(),
        };
        runtime.snapshot.cancellation.cancel();
        let revision = runtime.snapshot.revision.wrapping_add(1);
        runtime.snapshot = RuntimeSnapshot {
            identity: Some(identity),
            contacts,
            revision,
            cancellation: CancellationToken::new(),
        };
        self.failed_runtime_revision.store(u64::MAX, Relaxed);
        self.runtime_applied.notify_waiters();
        revision
    }

    pub(crate) fn replace_desired_identity_infallible(&self, identity: SecretKey) -> u64 {
        let contacts = match self.desired_runtime.lock() {
            Ok(runtime) => runtime.snapshot.contacts.clone(),
            Err(poisoned) => poisoned.into_inner().snapshot.contacts.clone(),
        };
        self.replace_desired_runtime_infallible(identity, contacts)
    }

    pub(crate) fn restart_desired_runtime_infallible(&self) -> u64 {
        let runtime = match self.desired_runtime.lock() {
            Ok(runtime) => runtime.snapshot.clone(),
            Err(poisoned) => poisoned.into_inner().snapshot.clone(),
        };
        match runtime.identity {
            Some(identity) => self.replace_desired_runtime_infallible(identity, runtime.contacts),
            None => runtime.revision,
        }
    }

    pub(crate) fn remove_desired_contact_infallible(&self, peer: PublicKey) {
        let runtime = match self.desired_runtime.lock() {
            Ok(runtime) => runtime.snapshot.clone(),
            Err(poisoned) => poisoned.into_inner().snapshot.clone(),
        };
        let contacts: Vec<_> = runtime
            .contacts
            .iter()
            .filter(|contact| contact.peer_id != peer)
            .cloned()
            .collect();
        if contacts.len() != runtime.contacts.len()
            && let Some(identity) = runtime.identity
        {
            self.replace_desired_runtime_infallible(identity, contacts);
        }
    }

    pub(crate) fn add_desired_contact_infallible(&self, contact: Contact) {
        let mut runtime = match self.desired_runtime.lock() {
            Ok(runtime) => runtime,
            Err(poisoned) => poisoned.into_inner(),
        };
        if runtime
            .snapshot
            .contacts
            .iter()
            .all(|existing| existing.peer_id != contact.peer_id)
        {
            runtime.snapshot.contacts.push(contact);
        }
    }

    pub(crate) fn is_runtime_applied(&self) -> Result<bool> {
        Ok(self.desired_runtime()?.revision == self.applied_runtime_revision.load(Relaxed))
    }

    pub(crate) fn mark_runtime_applied(&self, revision: u64) -> Result<bool> {
        if self.desired_runtime()?.revision == revision {
            self.applied_runtime_revision.store(revision, Relaxed);
            self.runtime_applied.notify_waiters();
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub(crate) fn mark_runtime_setup_failed(&self, revision: u64) -> Result<bool> {
        if self.desired_runtime()?.revision == revision {
            self.failed_runtime_revision.store(revision, Relaxed);
            self.runtime_applied.notify_waiters();
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub(crate) async fn wait_for_runtime_applied(&self, revision: u64) -> Result<()> {
        loop {
            let notified = self.runtime_applied.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.desired_runtime()?.revision != revision {
                return Err(ErrorKind::RuntimeSuperseded.into());
            }
            if self.applied_runtime_revision.load(Relaxed) == revision {
                return Ok(());
            }
            if self.failed_runtime_revision.load(Relaxed) == revision {
                return Err(ErrorKind::RuntimeSetupFailed.into());
            }
            if self.stop_manager.is_cancelled() {
                return Err(ErrorKind::RuntimeManagerStopped.into());
            }
            select! {
                biased;
                _ = self.stop_manager.cancelled() => return Err(ErrorKind::RuntimeManagerStopped.into()),
                _ = notified => (),
            }
        }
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
        self.replace_desired_identity_infallible(identity);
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
        let revision = self
            .runtime
            .replace_desired_runtime_infallible(self.identity, self.contacts);
        self.runtime.wait_for_runtime_applied(revision).await
    }
}

#[cfg(test)]
mod prepared_switch_tests {
    use super::{CallSlot, CallSlotState, PreparedSwitchLease, RuntimeIntent};
    use iroh::SecretKey;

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

    #[test]
    fn only_matching_desired_revision_becomes_applied() {
        let state = RuntimeIntent::new(&Default::default());
        let first_revision =
            state.replace_desired_runtime_infallible(SecretKey::generate(), Vec::new());
        assert!(state.is_runtime_applied().is_ok_and(|applied| !applied));
        assert!(
            state
                .mark_runtime_applied(first_revision)
                .is_ok_and(|published| published)
        );

        let second_revision =
            state.replace_desired_runtime_infallible(SecretKey::generate(), Vec::new());
        assert_ne!(first_revision, second_revision);
        assert!(
            state
                .mark_runtime_applied(first_revision)
                .is_ok_and(|published| !published)
        );
        assert!(state.is_runtime_applied().is_ok_and(|applied| !applied));
        assert!(
            state
                .mark_runtime_applied(second_revision)
                .is_ok_and(|published| published)
        );
        assert!(state.is_runtime_applied().is_ok_and(|applied| applied));
    }
}
