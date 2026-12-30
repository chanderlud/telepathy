use super::{KnownContact, RuntimeIntent};
use crate::types::Contact;
use iroh::PublicKey;
use std::collections::hash_map::Entry;
use tracing::warn;

impl RuntimeIntent {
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
}
