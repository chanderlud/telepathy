//! The sessions with contacts, and the peers that are blocked.

use super::TelepathyHandle;
use crate::engine::Result;
use crate::types::Contact;
use iroh::PublicKey;
use telepathy_audio::devices::AudioHost;
use tracing::{error, warn};

impl<H> TelepathyHandle<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub async fn start_session(&self, contact: &Contact) {
        if let Err(error) = self.try_start_session(contact).await {
            warn!(event = "start_session_identity_switch_blocked", error = %error);
        }
    }

    pub async fn try_start_session(&self, contact: &Contact) -> Result<()> {
        self.manager.start_session(&self.runtime, contact).await
    }

    /// Records an added or changed contact without dialing it. [`Self::stop_session`] is
    /// the way back.
    pub fn update_contact(&self, contact: &Contact) {
        self.runtime.update_contact(contact.clone());
    }

    /// Ends the session, dial, accept and pending call of a deleted contact. Every other
    /// session keeps running and the runtime is not replaced.
    pub async fn stop_session(&self, contact: &Contact) {
        self.runtime.retire_contact(contact.peer_id);
        self.disconnect(contact.peer_id).await;
    }

    /// Removes the contact and refuses the peer until [`Self::unblock_peer`], directly and
    /// in rooms. The call, room or join it is in ends as if the user hung up, without an
    /// event, and is over when this returns.
    pub async fn block_peer(&self, peer: PublicKey) {
        self.runtime.block_peer(peer);
        let owner = self.call_slot.snapshot();
        let ended = if owner.direct_peer == Some(peer) {
            self.hang_up(owner.id());
            Some(owner.id())
        } else {
            self.rooms.end_with_member(&peer).await
        };
        // Disconnects before the wait, so a stuck call cannot keep the peer connected.
        self.disconnect(peer).await;
        if let Some(call) = ended {
            self.await_release(call).await;
        }
    }

    /// Lets the peer be added again. This does not make it a contact.
    pub fn unblock_peer(&self, peer: PublicKey) {
        self.runtime.unblock_peer(peer);
    }

    /// Ends the peer's session and whatever waits for one. The runtime has to refuse the
    /// peer first, or it could connect again at once.
    async fn disconnect(&self, peer: PublicKey) {
        if let Err(error) = self.audio.reset_peer_output_volume(&peer) {
            error!("reset_peer_output_volume failed: {}", error);
        }
        // The directory removes the entry and releases its pending call in one turn,
        // so a replacement that has already been published keeps its slot.
        if let Some(directory) = self.directories.get()
            && let Some(session) = directory.stop_peer(peer).await
        {
            session.teardown().await;
        }
        self.directories.forget_hang_ups(peer);
        self.rooms.request_reconcile();
    }
}
