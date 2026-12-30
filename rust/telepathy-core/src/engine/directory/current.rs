//! The directory of the live manager iteration, for whatever outlives one.

use super::{DirectoryHandle, SessionRelation, WithdrawnOffers};
use crate::engine::session::SessionState;
use iroh::PublicKey;
use std::sync::{Arc, Mutex as StdMutex};
use tracing::warn;
use uuid::Uuid;

/// The live iteration's directory. It is installed before preload and withdrawn only
/// after the directory closes, so cleanup requests reach it throughout the drain.
#[derive(Default)]
pub(crate) struct CurrentDirectory(StdMutex<Directories>);

impl CurrentDirectory {
    fn lock(&self) -> std::sync::MutexGuard<'_, Directories> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn get(&self) -> Option<DirectoryHandle> {
        self.lock().live.clone()
    }

    /// Makes `directory` the live one. It goes on telling the peers of an earlier
    /// iteration that the user hung up, but only under the same `identity`. Under another
    /// one that would tell them who else the user is.
    pub(crate) fn install(&self, directory: &DirectoryHandle, identity: PublicKey) {
        let mut directories = self.lock();
        directories.live = Some(directory.clone());
        let withdrawn = directory.withdrawn().clone();
        match directories.withdrawn.replace((identity, withdrawn)) {
            Some((earlier, withdrawn)) if earlier == identity => {
                directory.withdrawn().continue_from(&withdrawn);
            }
            _ => {}
        }
    }

    /// Forgets the hang-ups to a deleted contact, which the next iteration would repeat. Between
    /// two iterations no directory is there to do it.
    pub(crate) fn forget_hang_ups(&self, peer: PublicKey) {
        if let Some((_, withdrawn)) = &self.lock().withdrawn {
            withdrawn.clear_peer(peer);
        }
    }

    pub(crate) fn withdraw(&self, directory: &DirectoryHandle) {
        self.lock().live.take_if(|live| live.is_same(directory));
    }

    pub(crate) async fn session(&self, peer: &PublicKey) -> Option<Arc<SessionState>> {
        self.get()?.session(peer).await
    }

    /// Records that the user hung up on the own `offer_id` to `peer`. It may be parked on the
    /// callee's side by a dial collision, and then a replacement session delivers the hang-up.
    pub(crate) fn record_withdrawn_offer(&self, peer: PublicKey, offer_id: u64) {
        if let Some(directory) = self.get() {
            directory.withdrawn().record(peer, offer_id);
        }
    }
}

#[derive(Default)]
struct Directories {
    live: Option<DirectoryHandle>,
    /// The hang-ups of the latest iteration, and the identity they belong to.
    withdrawn: Option<(PublicKey, WithdrawnOffers)>,
}

/// Lets a room signal the current sessions and check a joining transport. A room can
/// outlive one iteration, so it always asks the live directory.
#[derive(Clone)]
pub(crate) struct RoomSessions(Arc<CurrentDirectory>);

impl RoomSessions {
    pub(crate) fn new(directories: Arc<CurrentDirectory>) -> Self {
        Self(directories)
    }

    pub(crate) async fn notify_members(&self, members: &[PublicKey], generation: u64) {
        if let Some(directory) = self.0.get() {
            directory.notify_members(members.to_vec(), generation).await;
        }
    }

    pub(crate) async fn is_current(&self, peer: PublicKey, id: Uuid) -> bool {
        let relation = match self.0.get() {
            Some(directory) => directory.relation(peer, id).await,
            None => SessionRelation::Absent,
        };
        match relation {
            SessionRelation::Current => return true,
            SessionRelation::Replaced => {
                warn!(event = "room_join_stale_session", peer.id = %peer)
            }
            SessionRelation::Absent => {
                warn!(event = "room_join_missing_session", peer.id = %peer)
            }
        }
        false
    }
}
