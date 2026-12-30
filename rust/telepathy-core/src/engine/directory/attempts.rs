//! Our direct dials, and the inbound connections that count against them.

use super::{DirectoryClosed, DirectoryHandle, DirectoryState, IncomingCandidateLease};
use crate::engine::Result;
use crate::engine::runtime::{DialQueue, RuntimeIntent};
use iroh::PublicKey;
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use tokio::sync::mpsc::OwnedPermit;
use tokio::sync::{Notify, oneshot};
use tokio_util::sync::CancellationToken;

/// Our outbound direct dials that are still connecting, per peer.
#[derive(Clone, Default)]
pub(crate) struct InFlightDials {
    inner: Arc<(StdMutex<HashMap<PublicKey, usize>>, Notify)>,
}

impl InFlightDials {
    pub(super) fn begin(&self, peer: PublicKey, attempt: oneshot::Sender<()>) -> InFlightDial {
        *self.inner.0.lock().unwrap().entry(peer).or_default() += 1;
        InFlightDial {
            dials: self.clone(),
            peer,
            _attempt: attempt,
        }
    }

    pub(crate) fn in_flight(&self, peer: PublicKey) -> bool {
        self.inner.0.lock().unwrap().contains_key(&peer)
    }

    pub(crate) async fn wait_landed(&self, peer: PublicKey) {
        loop {
            let changed = self.inner.1.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if !self.in_flight(peer) {
                return;
            }
            changed.await;
        }
    }
}

/// Marks one outbound dial as connecting until dropped.
pub(crate) struct InFlightDial {
    dials: InFlightDials,
    peer: PublicKey,
    /// The directory ends the dial's attempt when this drops.
    _attempt: oneshot::Sender<()>,
}

impl Drop for InFlightDial {
    fn drop(&mut self) {
        let mut dials = self.dials.inner.0.lock().unwrap();
        if let Some(count) = dials.get_mut(&self.peer) {
            *count -= 1;
            if *count == 0 {
                dials.remove(&self.peer);
            }
        }
        drop(dials);
        self.dials.inner.1.notify_waiters();
    }
}

/// Worker lifetimes the directory observes alongside its turns.
pub(crate) enum Completion {
    IncomingCandidate { peer: PublicKey, attempt_id: u64 },
    Dial { peer: PublicKey, attempt_id: u64 },
}

impl DirectoryHandle {
    pub(crate) async fn begin_direct_attempt(&self, peer: PublicKey) -> u64 {
        self.turn(move |state| state.begin_direct_attempt(peer))
            .await
            .unwrap_or(0)
    }

    /// Records a public start's attempt and enqueues its dial in one turn, if the
    /// iteration is still live and the contact was not removed since the start recorded
    /// it.
    pub(crate) async fn submit_start(
        &self,
        runtime: Arc<RuntimeIntent>,
        revision: u64,
        peer_token: CancellationToken,
        queue: DialQueue,
        permit: OwnedPermit<(PublicKey, u64)>,
        peer: PublicKey,
    ) -> Result<()> {
        self.turn(move |state| {
            if !state.is_accepting() {
                return Err(crate::engine::error::ErrorKind::RuntimeNotReady.into());
            }
            runtime.submit_if_current(revision, peer, &peer_token, &queue, || {
                let attempt_id = state.begin_direct_attempt(peer);
                permit.send((peer, attempt_id));
            })
        })
        .await
        .unwrap_or_else(|DirectoryClosed| {
            Err(crate::engine::error::ErrorKind::RuntimeNotReady.into())
        })
    }

    /// See [`DirectoryState::begin_dial`]. A closed directory has no attempts.
    pub(crate) async fn begin_dial(&self, peer: PublicKey, attempt_id: u64) -> InFlightDial {
        self.turn(move |state| state.begin_dial(peer, attempt_id))
            .await
            .unwrap_or_else(|DirectoryClosed| self.dials.begin(peer, oneshot::channel().0))
    }

    pub(crate) async fn complete_direct_attempt(&self, peer: PublicKey, attempt_id: u64) {
        _ = self
            .turn(move |state| state.complete_direct_attempt(peer, attempt_id))
            .await;
    }

    pub(crate) async fn is_current_direct_attempt(&self, peer: PublicKey, attempt_id: u64) -> bool {
        self.turn(move |state| state.is_current_direct_attempt(peer, attempt_id))
            .await
            .unwrap_or(false)
    }

    /// Counts an inbound connection against the peer's live direct attempt
    /// until the returned lease drops.
    pub(crate) async fn hand_off_incoming_candidate(
        &self,
        peer: PublicKey,
    ) -> Option<IncomingCandidateLease> {
        self.turn(move |state| state.hand_off_incoming_candidate(peer))
            .await
            .ok()
            .flatten()
    }
}

impl DirectoryState {
    pub(crate) fn begin_direct_attempt(&mut self, peer: PublicKey) -> u64 {
        let (id, changed) = self.availability.begin_direct_attempt(peer);
        self.changed(changed.0);
        id
    }

    /// Marks the dial of `attempt_id` as connecting. The attempt ends with the marker, so a
    /// start that the user makes once the dial's outcome shows gets a dial of its own.
    pub(crate) fn begin_dial(&mut self, peer: PublicKey, attempt_id: u64) -> InFlightDial {
        let (held, landed) = oneshot::channel::<()>();
        self.completions.push(Box::pin(async move {
            _ = landed.await;
            Completion::Dial { peer, attempt_id }
        }));
        self.dials.begin(peer, held)
    }

    pub(crate) fn complete_direct_attempt(&mut self, peer: PublicKey, attempt_id: u64) {
        let changed = self.availability.complete_direct_attempt(peer, attempt_id);
        self.changed(changed.0);
    }

    pub(crate) fn is_current_direct_attempt(&self, peer: PublicKey, attempt_id: u64) -> bool {
        self.availability
            .is_current_direct_attempt(peer, attempt_id)
    }

    /// Counts an inbound connection against the peer's live attempt until the
    /// returned lease drops.
    pub(crate) fn hand_off_incoming_candidate(
        &mut self,
        peer: PublicKey,
    ) -> Option<IncomingCandidateLease> {
        let attempt_id = self.availability.hand_off_incoming_candidate(peer)?;
        self.changed(true);
        let (held, released) = oneshot::channel::<()>();
        self.completions.push(Box::pin(async move {
            _ = released.await;
            Completion::IncomingCandidate { peer, attempt_id }
        }));
        Some(IncomingCandidateLease { _held: held })
    }

    pub(crate) fn release_incoming_candidate(&mut self, peer: PublicKey, attempt_id: u64) {
        let changed = self
            .availability
            .release_incoming_candidate(peer, attempt_id);
        self.changed(changed.0);
    }

    pub(crate) fn complete(&mut self, completion: Completion) {
        match completion {
            Completion::IncomingCandidate { peer, attempt_id } => {
                self.release_incoming_candidate(peer, attempt_id)
            }
            Completion::Dial { peer, attempt_id } => self.complete_direct_attempt(peer, attempt_id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;
    use iroh::SecretKey;

    #[test]
    fn a_peer_is_being_dialed_until_its_last_dial_lands() {
        let dials = InFlightDials::default();
        let [peer, other_peer] = [(); 2].map(|()| SecretKey::generate().public());
        assert!(!dials.in_flight(peer));
        let first = dials.begin(peer, oneshot::channel().0);
        let second = dials.begin(peer, oneshot::channel().0);
        assert!(dials.in_flight(peer) && !dials.in_flight(other_peer));
        let mut landed = std::pin::pin!(dials.wait_landed(peer));
        assert!(landed.as_mut().now_or_never().is_none());

        drop(first);
        assert!(dials.in_flight(peer));
        assert!(landed.as_mut().now_or_never().is_none());
        drop(second);

        assert!(!dials.in_flight(peer));
        assert!(landed.now_or_never().is_some());
        assert!(dials.wait_landed(other_peer).now_or_never().is_some());
    }
}
