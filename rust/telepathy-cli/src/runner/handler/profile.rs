//! The identity, its contacts and the blocked peers.

use crate::frontend::Hub;
use crate::runner::SharedTelepathy;
use base64::Engine;
use telepathy_audio::devices::AudioHost;
use telepathy_core::types::{Contact, IDENTITY_KEY_LENGTH_MESSAGE, PublicKey};

pub(super) async fn set_identity<H>(
    telepathy: &SharedTelepathy<H>,
    hub: &Hub,
    key_b64: String,
    blocked: Vec<String>,
) -> Result<(), String>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(key_b64)
        .map_err(|err| format!("invalid base64 identity: {err}"))?;
    let key: [u8; 32] = decoded
        .try_into()
        .map_err(|_| IDENTITY_KEY_LENGTH_MESSAGE.to_string())?;
    let blocked = blocked
        .iter()
        .map(|peer_id| parse_peer_id(peer_id))
        .collect::<Result<_, _>>()?;
    telepathy
        .set_identity(&key, Vec::new(), blocked)
        .await
        .map_err(|error| error.to_string())?;
    // Contacts passed with the identity would be dialed at every
    // start. Here only start_session dials a contact.
    for contact in hub.contacts.read().await.values() {
        telepathy.update_contact(contact);
    }
    Ok(())
}

pub(super) async fn add_contact<H>(
    telepathy: &SharedTelepathy<H>,
    hub: &Hub,
    id: String,
    nickname: String,
    peer_id: String,
) -> Result<(), String>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let contact =
        Contact::from_parts(id.clone(), nickname, peer_id, 0_f32).map_err(|err| err.message)?;
    let mut contacts = hub.contacts.write().await;
    // The core knows a contact by its peer, so removing one of two IDs would
    // also remove the other one's contact.
    let known_as = contacts
        .iter()
        .find(|(known_id, known)| **known_id != id && known.get_peer_id() == contact.get_peer_id());
    if let Some((known_id, _)) = known_as {
        return Err(format!("this peer is already the contact {known_id}"));
    }
    telepathy.update_contact(&contact);
    contacts.insert(id, contact);
    Ok(())
}

pub(super) async fn remove_contact<H>(
    telepathy: &SharedTelepathy<H>,
    hub: &Hub,
    id: String,
) -> Result<(), String>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    match hub.contacts.write().await.remove(&id) {
        Some(contact) => {
            telepathy.stop_session(&contact).await;
            Ok(())
        }
        None => Err(format!("unknown contact_id: {id}")),
    }
}

pub(super) async fn block_peer<H>(
    telepathy: &SharedTelepathy<H>,
    hub: &Hub,
    peer_id: String,
) -> Result<(), String>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let peer = parse_peer_id(&peer_id)?;
    hub.contacts
        .write()
        .await
        .retain(|_, contact| contact.get_peer_id() != peer);
    telepathy.block_peer(peer).await;
    Ok(())
}

pub(super) fn unblock_peer<H>(telepathy: &SharedTelepathy<H>, peer_id: String) -> Result<(), String>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    telepathy.unblock_peer(parse_peer_id(&peer_id)?);
    Ok(())
}

fn parse_peer_id(peer_id: &str) -> Result<PublicKey, String> {
    peer_id
        .parse()
        .map_err(|_| format!("invalid peer_id: {peer_id}"))
}
