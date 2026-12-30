mod contacts;
mod identity;
mod peer_scope;
mod readiness;
mod start;

pub use identity::PreparedIdentitySwitch;
pub(crate) use peer_scope::PeerScope;
use readiness::Readiness;
pub(crate) use readiness::{DialQueue, ReadyRuntime, RuntimeReadiness};
pub(crate) use start::RecordedStart;

use crate::engine::Result;
use crate::engine::error::ErrorKind;
use crate::types::{Contact, NetworkConfig};
use iroh::{PublicKey, SecretKey};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use tokio::sync::{Mutex, Notify, RwLock};
use tokio_util::sync::CancellationToken;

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

#[cfg(test)]
mod tests;
