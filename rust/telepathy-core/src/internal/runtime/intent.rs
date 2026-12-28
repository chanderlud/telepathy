use crate::internal::Result;
use crate::internal::call::slot::{CallSlot, CallSlotLease, Exclusive};
use crate::internal::directory::DirectoryHandle;
use crate::internal::error::ErrorKind;
use crate::types::{Contact, NetworkConfig};
use iroh::{PublicKey, SecretKey};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::future::pending;
use std::ops::Deref;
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

pub(crate) type DialQueue = Sender<(PublicKey, u64)>;

/// Desired runtime and the manager's revision-specific readiness, shared by one handle.
#[derive(Default)]
pub(crate) struct RuntimeIntent {
    identity: RwLock<Option<SecretKey>>,

    pub(crate) stop_manager: CancellationToken,
    manager_started: AtomicBool,

    /// Runtime configuration the manager is converging toward.
    desired_runtime: StdMutex<DesiredRuntime>,

    runtime_applied: Notify,

    /// Serializes public session starts with identity-switch installation.
    pub(crate) identity_session_gate: Arc<Mutex<()>>,

    pub(crate) network_config: NetworkConfig,
}

impl RuntimeIntent {
    pub(crate) fn new(network_config: &NetworkConfig) -> Self {
        Self {
            network_config: network_config.clone(),
            ..Self::default()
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
        // Every peer token was a child of the cancelled revision; the new
        // revision starts its peers afresh.
        runtime.peers.clear();
        self.runtime_applied.notify_waiters();
        runtime.snapshot.revision
    }

    fn replace_desired_runtime_infallible(
        &self,
        identity: SecretKey,
        contacts: Vec<Contact>,
        blocked: Vec<PublicKey>,
    ) -> u64 {
        let mut runtime = self.desired_infallible();
        runtime.snapshot.identity = Some(identity);
        let blocked: HashSet<_> = blocked.into_iter().collect();
        runtime.snapshot.contacts = contacts
            .into_iter()
            .filter(|contact| !blocked.contains(&contact.peer_id))
            .map(|contact| {
                let known = KnownContact {
                    contact,
                    dial: true,
                };
                (known.contact.peer_id, known)
            })
            .collect();
        runtime.blocked = blocked;
        self.advance(&mut runtime)
    }

    pub(super) fn restart_desired_runtime_infallible(&self) -> u64 {
        let mut runtime = self.desired_infallible();
        if runtime.snapshot.identity.is_some() {
            self.advance(&mut runtime);
        }
        runtime.snapshot.revision
    }

    /// Retires one contact without replacing the runtime. A start recorded before the
    /// removal can no longer submit, and the peer's dial, accept and lookup work is
    /// cancelled.
    pub(crate) fn retire_contact(&self, peer: PublicKey) {
        self.desired_infallible().retire(peer);
    }

    /// Retires the contact and refuses the peer until [`Self::unblock_peer`]. Work that
    /// took the peer's scope before this is cancelled, and work that takes it later finds
    /// the peer blocked.
    pub(crate) fn block_peer(&self, peer: PublicKey) {
        let mut runtime = self.desired_infallible();
        runtime.blocked.insert(peer);
        runtime.retire(peer);
    }

    pub(crate) fn unblock_peer(&self, peer: PublicKey) {
        self.desired_infallible().blocked.remove(&peer);
    }

    pub(crate) fn is_blocked(&self, peer: PublicKey) -> bool {
        self.desired_infallible().blocked.contains(&peer)
    }

    /// Admits `contact` when it connects, under its current name and volume.
    /// It is not dialed for this. A blocked peer does not become a contact.
    pub(crate) fn update_contact(&self, contact: Contact) {
        let mut runtime = self.desired_infallible();
        if runtime.blocked.contains(&contact.peer_id) {
            warn!(event = "blocked_contact_ignored", peer.id = %contact.peer_id);
            return;
        }
        match runtime.snapshot.contacts.entry(contact.peer_id) {
            Entry::Occupied(mut known) => known.get_mut().contact = contact,
            Entry::Vacant(unknown) => {
                unknown.insert(KnownContact {
                    contact,
                    dial: false,
                });
            }
        }
    }

    /// The contact `peer` is in the current revision, as the user last saved it.
    pub(crate) fn contact(&self, peer: PublicKey) -> Option<Contact> {
        let runtime = self.desired_infallible();
        let known = runtime.snapshot.contacts.get(&peer)?;
        Some(known.contact.clone())
    }

    /// The scope of work for `peer` in the current revision. Rooms admit peers that are
    /// not contacts, so `peer` need not be a desired contact.
    pub(crate) fn peer_scope(self: &Arc<Self>, peer: PublicKey) -> PeerScope {
        let mut runtime = self.desired_infallible();
        self.hold_peer_scope(&mut runtime, peer)
    }

    /// The scope of a direct dial for `peer`, or `None` once the contact is no
    /// longer desired, so a dial queued before a removal is never launched.
    pub(crate) fn desired_peer_scope(self: &Arc<Self>, peer: PublicKey) -> Option<PeerScope> {
        let mut runtime = self.desired_infallible();
        runtime
            .is_desired(peer)
            .then(|| self.hold_peer_scope(&mut runtime, peer))
    }

    fn hold_peer_scope(
        self: &Arc<Self>,
        runtime: &mut DesiredRuntime,
        peer: PublicKey,
    ) -> PeerScope {
        let intent = runtime.peer(peer);
        intent.holders += 1;
        PeerScope {
            runtime: Arc::clone(self),
            peer,
            token: intent.token.clone(),
        }
    }

    /// Releases one hold on the entry `token` identifies, unless a removal or runtime
    /// replacement has already dropped that entry.
    fn release_peer_scope(&self, peer: PublicKey, token: &CancellationToken) {
        let mut runtime = self.desired_infallible();
        let Some(intent) = runtime
            .peers
            .get_mut(&peer)
            .filter(|intent| intent.token == *token)
        else {
            return;
        };
        intent.holders = intent.holders.saturating_sub(1);
        if intent.holders == 0 && !runtime.is_desired(peer) {
            runtime.peers.remove(&peer);
        }
    }

    pub(super) async fn record_start(self: &Arc<Self>, contact: &Contact) -> Result<RecordedStart> {
        // A request that waits behind a prepared switch must not add the old identity's
        // contact to the replacement. The peer's scope is held from before the wait, so
        // that a removal of the contact supersedes the start instead of the start adding
        // it back.
        let (expected, superseded, original_queue, peer_scope) = {
            let mut runtime = self.desired()?;
            if runtime.blocked.contains(&contact.peer_id) {
                return Err(ErrorKind::PeerBlocked(contact.peer_id).into());
            }
            let peer_scope = self.hold_peer_scope(&mut runtime, contact.peer_id);
            (
                runtime.snapshot.revision,
                runtime.snapshot.cancellation.clone(),
                runtime.ready().cloned(),
                peer_scope,
            )
        };
        let _gate = select! {
            biased;
            _ = superseded.cancelled() => return Err(ErrorKind::RuntimeSuperseded.into()),
            _ = self.stop_manager.cancelled() => return Err(ErrorKind::RuntimeNotReady.into()),
            _ = peer_scope.cancelled() => return Err(ErrorKind::RuntimeSuperseded.into()),
            gate = self.identity_session_gate.lock() => gate,
        };
        let mut runtime = self.desired()?;
        if runtime.snapshot.revision != expected {
            return Err(ErrorKind::RuntimeSuperseded.into());
        }
        let peer_token = peer_scope.token.clone();
        if !runtime.has_peer_token(contact.peer_id, &peer_token) {
            return Err(ErrorKind::RuntimeSuperseded.into());
        }
        if let Some(original) = original_queue.as_ref() {
            runtime.check_queue(&original.queue)?;
        }
        // The caller's copy may be older than what the user saved since, so a known
        // contact keeps its name.
        runtime
            .snapshot
            .contacts
            .entry(contact.peer_id)
            .or_insert_with(|| KnownContact {
                contact: contact.clone(),
                dial: true,
            })
            .dial = true;
        let recorded = RecordedStart {
            revision: expected,
            peer_token,
            superseded,
            ready: runtime.ready().cloned(),
        };
        // The scope's release takes this lock.
        drop(runtime);
        drop(peer_scope);
        Ok(recorded)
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
        peer: PublicKey,
        peer_token: &CancellationToken,
        queue: &DialQueue,
        submit: impl FnOnce(),
    ) -> Result<()> {
        let runtime = self.desired()?;
        if runtime.snapshot.revision != revision {
            return Err(ErrorKind::RuntimeSuperseded.into());
        }
        // A removal of this contact after the start recorded it supersedes the start.
        if !runtime.has_peer_token(peer, peer_token) {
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

impl RuntimeIntent {
    pub(crate) async fn peer_id(&self) -> PublicKey {
        if let Some(keypair) = self.identity.read().await.as_ref() {
            keypair.public()
        } else {
            SecretKey::generate().public()
        }
    }

    pub(crate) async fn set_identity(
        &self,
        identity: SecretKey,
        contacts: Vec<Contact>,
        blocked: Vec<PublicKey>,
    ) {
        self.set_current_identity(identity.clone()).await;
        self.replace_desired_runtime_infallible(identity, contacts, blocked);
    }

    pub(crate) async fn set_current_identity(&self, identity: SecretKey) {
        *self.identity.write().await = Some(identity);
    }

    pub(crate) async fn prepare_switch(
        self: &Arc<Self>,
        slot: &CallSlot,
        identity: SecretKey,
        contacts: Vec<Contact>,
        blocked: Vec<PublicKey>,
    ) -> Result<PreparedIdentitySwitch> {
        let session_gate = self.identity_session_gate.clone().lock_owned().await;
        let lease = CallSlotLease::acquire(slot, Exclusive::IdentitySwitch)
            .ok_or(ErrorKind::ManagerRestartDuringCall)?;
        Ok(PreparedIdentitySwitch {
            identity,
            contacts,
            blocked,
            runtime: Arc::clone(self),
            _session_gate: session_gate,
            _lease: lease,
        })
    }
}

/// Immutable runtime target captured by one manager generation.
#[derive(Clone)]
pub(crate) struct RuntimeSnapshot {
    pub(crate) identity: Option<SecretKey>,
    contacts: HashMap<PublicKey, KnownContact>,
    pub(crate) revision: u64,
    pub(crate) cancellation: CancellationToken,
}

impl RuntimeSnapshot {
    /// The contacts the manager dials when it starts.
    pub(super) fn dial_targets(&self) -> impl Iterator<Item = PublicKey> {
        self.contacts
            .iter()
            .filter(|(_, known)| known.dial)
            .map(|(peer, _)| *peer)
    }
}

/// A contact of the desired identity. The core admits it when it connects, without
/// asking the frontend.
#[derive(Clone)]
struct KnownContact {
    contact: Contact,
    /// Whether the manager dials the contact whenever it starts. A contact that
    /// was only added or changed is not dialed until a session start asks for it.
    dial: bool,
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

enum Readiness {
    Pending,
    Ready(ReadyRuntime),
    Failed,
}

/// Latest requested runtime. Replacing it cancels obsolete manager setup.
struct DesiredRuntime {
    snapshot: RuntimeSnapshot,
    readiness: Readiness,
    /// Peers the user blocked. None of them is among the snapshot's contacts.
    blocked: HashSet<PublicKey>,
    /// The scope of each peer's work in the current revision. An entry lives only while
    /// the peer is a desired contact or a worker holds its [`PeerScope`], so a refused
    /// stranger leaves nothing behind.
    peers: HashMap<PublicKey, PeerIntent>,
}

impl DesiredRuntime {
    fn retire(&mut self, peer: PublicKey) {
        self.snapshot.contacts.remove(&peer);
        if let Some(intent) = self.peers.remove(&peer) {
            intent.token.cancel();
        }
    }

    fn peer(&mut self, peer: PublicKey) -> &mut PeerIntent {
        let cancellation = &self.snapshot.cancellation;
        self.peers.entry(peer).or_insert_with(|| PeerIntent {
            token: cancellation.child_token(),
            holders: 0,
        })
    }

    fn has_peer_token(&self, peer: PublicKey, token: &CancellationToken) -> bool {
        self.peers
            .get(&peer)
            .is_some_and(|intent| intent.token == *token)
    }

    fn is_desired(&self, peer: PublicKey) -> bool {
        self.snapshot.contacts.contains_key(&peer)
    }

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
                contacts: HashMap::new(),
                revision: 0,
                cancellation: CancellationToken::new(),
            },
            blocked: HashSet::new(),
            peers: HashMap::new(),
        }
    }
}

struct PeerIntent {
    /// Also identifies the entry: one created after a removal or eviction has
    /// another token than a start recorded earlier.
    token: CancellationToken,
    /// Live [`PeerScope`]s taken from this entry.
    holders: usize,
}

/// A worker's hold on one peer's scope. It keeps the peer's entry, so that removing the
/// contact still cancels the worker.
pub(crate) struct PeerScope {
    runtime: Arc<RuntimeIntent>,
    peer: PublicKey,
    token: CancellationToken,
}

impl Deref for PeerScope {
    type Target = CancellationToken;

    fn deref(&self) -> &CancellationToken {
        &self.token
    }
}

impl Drop for PeerScope {
    fn drop(&mut self) {
        self.runtime.release_peer_scope(self.peer, &self.token);
    }
}

/// What a public start captured when it recorded its contact.
pub(crate) struct RecordedStart {
    pub(crate) revision: u64,
    pub(crate) peer_token: CancellationToken,
    pub(crate) superseded: CancellationToken,
    pub(crate) ready: Option<ReadyRuntime>,
}

/// Validated target plus its exact prepared-switch lease.
pub struct PreparedIdentitySwitch {
    identity: SecretKey,
    contacts: Vec<Contact>,
    blocked: Vec<PublicKey>,
    runtime: Arc<RuntimeIntent>,
    _session_gate: tokio::sync::OwnedMutexGuard<()>,
    _lease: CallSlotLease,
}

impl PreparedIdentitySwitch {
    pub async fn commit(self) -> Result<()> {
        self.runtime.require_manager_started()?;
        let revision = self.runtime.replace_desired_runtime_infallible(
            self.identity,
            self.contacts,
            self.blocked,
        );
        self.runtime
            .await_runtime_applied(Some(revision), None)
            .await
            .map(drop)
    }
}

#[cfg(test)]
mod prepared_switch_tests {
    use super::{CallSlot, CallSlotLease, Exclusive, RuntimeIntent};
    use crate::internal::call::slot::CallSlotState;
    use crate::internal::error::ErrorKind;
    use crate::types::Contact;
    use futures_util::FutureExt;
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
        let revision = runtime.replace_desired_runtime_infallible(
            origin.clone(),
            vec![saved_contact.clone()],
            Vec::new(),
        );
        let new_contact = Contact::new(
            "Marisol Díaz".into(),
            SecretKey::generate().public().to_string(),
        )
        .unwrap();
        let prepared = runtime
            .prepare_switch(&slot, SecretKey::generate(), vec![new_contact], Vec::new())
            .await
            .unwrap();

        let outcome = tokio::time::timeout(Duration::from_secs(2), prepared.commit()).await;
        let desired = runtime.desired_runtime().unwrap();
        assert_eq!(
            desired.revision, revision,
            "BUG facade-2: commit advanced the desired revision before refusing"
        );
        let peers: Vec<_> = desired.dial_targets().collect();
        assert_eq!(peers, [saved_contact.peer_id]);
        assert_eq!(desired.identity.unwrap().public(), origin.public());
        assert!(matches!(
            outcome.expect("commit must return promptly"),
            Err(error) if matches!(error.kind, ErrorKind::RuntimeNotReady)
        ));
    }

    #[test]
    fn dropped_lease_releases_only_its_exact_slot_generation() {
        let slot = CallSlot::default();
        let lease = CallSlotLease::acquire(&slot, Exclusive::IdentitySwitch).unwrap();
        let stale_owner = lease.id();
        drop(lease);
        assert!(
            slot.acquire(Exclusive::AudioTest).is_some(),
            "a new owner takes the released slot"
        );
        assert!(!slot.end(stale_owner, None));
        assert_eq!(slot.current(), CallSlotState::AudioTest);
    }

    #[tokio::test]
    async fn readiness_rejects_stale_revisions_and_queues_from_same_revision_retries() {
        let state = Arc::new(RuntimeIntent::new(&Default::default()));
        let directory = || {
            crate::internal::directory::DirectoryHandle::new(
                CallSlot::default(),
                Default::default(),
            )
            .0
        };
        let first =
            state.replace_desired_runtime_infallible(SecretKey::generate(), Vec::new(), Vec::new());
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
        assert!(
            state
                .wait_for_runtime_applied(first)
                .now_or_never()
                .is_none(),
            "a retired iteration is not ready any more"
        );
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

        // A start recorded against the retry still cannot use the retired queue.
        let recorded = state.record_start(&contact).await.unwrap();
        let mut submissions = 0;
        let stale = state.submit_if_current(
            first,
            contact.peer_id,
            &recorded.peer_token,
            &captured.queue,
            || submissions += 1,
        );
        assert!(matches!(
            stale.unwrap_err().kind,
            super::ErrorKind::RuntimeNotReady
        ));
        state
            .submit_if_current(first, contact.peer_id, &recorded.peer_token, &retry, || {
                submissions += 1
            })
            .unwrap();
        assert_eq!(submissions, 1);

        let next =
            state.replace_desired_runtime_infallible(SecretKey::generate(), Vec::new(), Vec::new());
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

    #[tokio::test]
    async fn retiring_a_contact_supersedes_only_its_own_recorded_start() {
        let state = Arc::new(RuntimeIntent::default());
        let directory = || {
            crate::internal::directory::DirectoryHandle::new(
                CallSlot::default(),
                Default::default(),
            )
            .0
        };
        let revision =
            state.replace_desired_runtime_infallible(SecretKey::generate(), Vec::new(), Vec::new());
        let contact = |name: &str| {
            crate::types::Contact::new(name.to_owned(), SecretKey::generate().public().to_string())
                .unwrap()
        };
        let (removed, kept) = (contact("Søren Kierkegaard"), contact("Ada Lovelace"));
        let (queue, _receiver) = tokio::sync::mpsc::channel(8);
        assert!(
            state
                .mark_runtime_applied(revision, queue.clone(), directory())
                .unwrap()
        );
        let removed_start = state.record_start(&removed).await.unwrap();
        let kept_start = state.record_start(&kept).await.unwrap();
        let removed_scope = state.peer_scope(removed.peer_id);
        let kept_scope = state.peer_scope(kept.peer_id);

        state.retire_contact(removed.peer_id);

        let mut submissions = 0;
        let superseded = state.submit_if_current(
            removed_start.revision,
            removed.peer_id,
            &removed_start.peer_token,
            &queue,
            || submissions += 1,
        );
        assert!(matches!(
            superseded.unwrap_err().kind,
            super::ErrorKind::RuntimeSuperseded
        ));
        state
            .submit_if_current(
                kept_start.revision,
                kept.peer_id,
                &kept_start.peer_token,
                &queue,
                || submissions += 1,
            )
            .unwrap();
        assert_eq!(submissions, 1, "only the kept contact's start may submit");
        assert!(removed_scope.is_cancelled() && !kept_scope.is_cancelled());
        assert!(
            !state.peer_scope(removed.peer_id).is_cancelled(),
            "a re-added contact starts afresh"
        );
        assert_eq!(
            state.revision().unwrap(),
            revision,
            "removal must not replace the runtime"
        );
        assert!(state.contact(removed.peer_id).is_none());
        assert!(state.contact(kept.peer_id).is_some());
        assert!(state.desired_peer_scope(removed.peer_id).is_none());
    }

    #[tokio::test]
    async fn only_a_started_contact_is_dialed_when_the_manager_restarts() {
        let state = Arc::new(RuntimeIntent::default());
        let mut contact = Contact::new(
            "Ife Bankole".into(),
            SecretKey::generate().public().to_string(),
        )
        .unwrap();
        state.replace_desired_runtime_infallible(SecretKey::generate(), Vec::new(), Vec::new());
        let dial_targets = || -> Vec<_> {
            state.restart_desired_runtime_infallible();
            state.desired_runtime().unwrap().dial_targets().collect()
        };

        state.update_contact(contact.clone());
        assert!(state.contact(contact.peer_id).is_some());
        assert!(dial_targets().is_empty(), "the contact was only added");

        state.record_start(&contact).await.unwrap();
        contact.set_nickname("Ifẹ́ Bánkọ́lé".into());
        state.update_contact(contact.clone());
        assert_eq!(dial_targets(), [contact.peer_id]);
        let known = state.contact(contact.peer_id).unwrap();
        assert_eq!(known.nickname, "Ifẹ́ Bánkọ́lé");
    }

    #[tokio::test]
    async fn removing_a_contact_while_its_start_waits_on_a_switch_supersedes_the_start() {
        let state = Arc::new(RuntimeIntent::default());
        let contact = Contact::new(
            "Mei Tanaka".into(),
            SecretKey::generate().public().to_string(),
        )
        .unwrap();
        let revision = state.replace_desired_runtime_infallible(
            SecretKey::generate(),
            vec![contact.clone()],
            Vec::new(),
        );
        let (queue, _receiver) = tokio::sync::mpsc::channel(8);
        let directory = crate::internal::directory::DirectoryHandle::new(
            CallSlot::default(),
            Default::default(),
        )
        .0;
        assert!(
            state
                .mark_runtime_applied(revision, queue, directory)
                .unwrap()
        );

        // A switch is prepared, a start for the existing contact waits behind it,
        // the contact is removed and the switch is dropped without committing.
        let switch = state
            .prepare_switch(
                &CallSlot::default(),
                SecretKey::generate(),
                Vec::new(),
                Vec::new(),
            )
            .await
            .unwrap();
        let mut start = std::pin::pin!(state.record_start(&contact));
        tokio::select! {
            biased;
            _ = &mut start => panic!("a prepared switch must hold the start"),
            _ = std::future::ready(()) => {}
        }
        state.retire_contact(contact.peer_id);
        drop(switch);

        let error = start
            .await
            .err()
            .expect("the removal must supersede the start");
        assert!(matches!(error.kind, ErrorKind::RuntimeSuperseded));
        assert!(
            state.desired_runtime().unwrap().contacts.is_empty(),
            "the waiting start must not add the removed contact back"
        );
        assert!(state.desired_peer_scope(contact.peer_id).is_none());
        assert_eq!(state.desired_infallible().peers.len(), 0);
    }

    #[tokio::test]
    async fn peer_entries_outlive_only_their_holders_and_desired_contacts() {
        let state = Arc::new(RuntimeIntent::default());
        let contact = crate::types::Contact::new(
            "Amara Okafor".into(),
            SecretKey::generate().public().to_string(),
        )
        .unwrap();
        state.replace_desired_runtime_infallible(
            SecretKey::generate(),
            vec![contact.clone()],
            Vec::new(),
        );
        let entries = || state.desired_infallible().peers.len();

        // Refused strangers: each accept takes a scope before the contact check
        // and drops it when the connection is closed.
        for _ in 0..64 {
            drop(state.peer_scope(SecretKey::generate().public()));
        }
        assert_eq!(entries(), 0, "refused strangers must leave no entries");

        // A room peer's entry lives while any worker holds its scope.
        let room_peer = SecretKey::generate().public();
        let room_dial = state.peer_scope(room_peer);
        let room_accept = state.peer_scope(room_peer);
        drop(room_dial);
        assert_eq!(entries(), 1);
        assert!(!room_accept.is_cancelled());
        drop(room_accept);
        assert_eq!(entries(), 0);

        // A desired contact keeps its entry, and so its token, without holders.
        drop(state.desired_peer_scope(contact.peer_id).unwrap());
        assert_eq!(entries(), 1);
        let recorded = state.record_start(&contact).await.unwrap();

        // Removal cancels a held scope and drops the entry. The holder's later
        // release and a re-created entry must not revive the recorded start.
        let accept = state.peer_scope(contact.peer_id);
        state.retire_contact(contact.peer_id);
        assert!(accept.is_cancelled());
        assert_eq!(entries(), 0);
        let fresh = state.peer_scope(contact.peer_id);
        drop(accept);
        assert_eq!(entries(), 1, "a stale release must not drop a newer entry");
        assert!(!fresh.is_cancelled());
        let (queue, _receiver) = tokio::sync::mpsc::channel(8);
        let directory = crate::internal::directory::DirectoryHandle::new(
            CallSlot::default(),
            Default::default(),
        )
        .0;
        assert!(
            state
                .mark_runtime_applied(recorded.revision, queue.clone(), directory)
                .unwrap()
        );
        let stale = state.submit_if_current(
            recorded.revision,
            contact.peer_id,
            &recorded.peer_token,
            &queue,
            || panic!("a start recorded before the removal must not submit"),
        );
        assert!(matches!(
            stale.unwrap_err().kind,
            super::ErrorKind::RuntimeSuperseded
        ));
        drop(fresh);
        assert_eq!(entries(), 0);
    }
}
