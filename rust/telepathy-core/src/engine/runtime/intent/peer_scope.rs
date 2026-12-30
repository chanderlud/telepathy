use super::{DesiredRuntime, RuntimeIntent};
use iroh::PublicKey;
use std::ops::Deref;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

impl RuntimeIntent {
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

    pub(super) fn hold_peer_scope(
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
}

/// A worker's hold on one peer's scope. It keeps the peer's entry, so that removing the
/// contact still cancels the worker.
pub(crate) struct PeerScope {
    runtime: Arc<RuntimeIntent>,
    peer: PublicKey,
    pub(super) token: CancellationToken,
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
