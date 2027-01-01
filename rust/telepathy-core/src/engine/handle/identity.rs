use super::TelepathyHandle;
use crate::engine::Result;
use crate::engine::error::ErrorKind;
use crate::engine::runtime::PreparedIdentitySwitch;
use crate::types::Contact;
use iroh::{PublicKey, SecretKey};
use std::collections::HashSet;
use telepathy_audio::devices::AudioHost;

impl<H> TelepathyHandle<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Sets the signing key, and the contacts and blocked peers that belong to it. The
    /// manager dials all contacts when it starts, except the blocked ones.
    pub async fn set_identity(
        &self,
        key: &[u8; 32],
        contacts: Vec<Contact>,
        blocked: Vec<PublicKey>,
    ) -> Result<()> {
        let identity = SecretKey::from_bytes(key);
        self.runtime.set_identity(identity, contacts, blocked).await;
        Ok(())
    }

    pub async fn prepare_identity_switch(
        &self,
        target_key: [u8; 32],
        target_contacts: Vec<Contact>,
        target_blocked: Vec<PublicKey>,
    ) -> Result<PreparedIdentitySwitch> {
        let target_identity = SecretKey::from_bytes(&target_key);
        validate_identity_switch_contacts(&target_contacts)?;
        self.runtime
            .prepare_switch(
                &self.call_slot,
                target_identity,
                target_contacts,
                target_blocked,
            )
            .await
    }
}

fn validate_identity_switch_contacts(contacts: &[Contact]) -> Result<()> {
    let mut peers = HashSet::with_capacity(contacts.len());
    if contacts
        .iter()
        .any(|contact| contact.is_room_only || !peers.insert(contact.peer_id))
    {
        return Err(ErrorKind::InvalidContactFormat.into());
    }
    Ok(())
}
