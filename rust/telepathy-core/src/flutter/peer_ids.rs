use crate::engine::room;
use crate::types::{DartError, IDENTITY_KEY_LENGTH_MESSAGE};
use flutter_rust_bridge::frb;
use iroh::{PublicKey, SecretKey};
use std::collections::HashSet;
use std::str::FromStr;

#[frb(sync)]
pub fn generate_keys() -> (String, Vec<u8>) {
    let pair = SecretKey::generate();

    let peer_id = pair.public();

    (peer_id.to_string(), pair.to_bytes().to_vec())
}

/// The peer ID that belongs to the secret key of a profile.
#[frb(sync)]
pub fn peer_id_from_key(key: Vec<u8>) -> Result<String, DartError> {
    let key: [u8; 32] = key
        .try_into()
        .map_err(|_| DartError::from(IDENTITY_KEY_LENGTH_MESSAGE.to_string()))?;

    Ok(SecretKey::from_bytes(&key).public().to_string())
}

#[frb(sync)]
pub fn room_hash(peers: Vec<String>) -> Result<String, DartError> {
    let members = peers
        .into_iter()
        .map(|peer| PublicKey::from_str(&peer).map_err(|_| DartError::from(peer)))
        .collect::<Result<HashSet<_>, _>>()?;

    Ok(format!("room-{}", room::room_hash(&members)))
}

#[frb(sync)]
pub fn validate_peer_id(peer_id: String) -> bool {
    PublicKey::from_str(&peer_id).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::call::slot::CallSlot;
    use tokio_util::sync::CancellationToken;

    /// The app names a saved room by this hash, and the core offers a joined room by its own.
    #[test]
    fn a_saved_room_has_the_hash_of_the_room_that_is_joined() {
        let rooms = room::RoomRegistry::new(&CallSlot::default());
        let [amara, bjorn, ines] = [(); 3].map(|()| SecretKey::generate().public());
        for members in [
            vec![],
            vec![amara],
            vec![amara, bjorn, ines],
            vec![ines, bjorn, amara],
            vec![amara, bjorn, bjorn, ines, bjorn],
        ] {
            let join = rooms
                .begin_join(&members, &CancellationToken::new())
                .unwrap();
            let listed = members.iter().map(PublicKey::to_string).collect();

            let saved = room_hash(listed).unwrap_or_else(|error| panic!("{}", error.message));

            assert_eq!(saved, format!("room-{}", join.identity().hash));
        }
    }

    #[test]
    fn the_hash_of_a_list_with_an_unreadable_member_names_that_member() {
        let readable = SecretKey::generate().public().to_string();
        let error = room_hash(vec![readable, "Björn".into()]).unwrap_err();
        assert_eq!(error.message, "Björn");
    }

    #[test]
    fn a_generated_key_belongs_to_its_peer_id() {
        let (peer_id, key) = generate_keys();
        let (other_peer_id, other_key) = generate_keys();

        assert_eq!(peer_id_from_key(key.clone()).unwrap(), peer_id);
        assert_eq!(peer_id_from_key(other_key).unwrap(), other_peer_id);
        assert_ne!(peer_id, other_peer_id);
        for invalid in [Vec::new(), key[1..].to_vec(), [key, vec![0]].concat()] {
            let error = peer_id_from_key(invalid).unwrap_err();
            assert_eq!(error.message, IDENTITY_KEY_LENGTH_MESSAGE);
        }
    }

    #[test]
    fn only_a_public_key_is_a_peer_id() {
        let (peer_id, _) = generate_keys();
        assert!(validate_peer_id(peer_id.clone()));
        for invalid in [
            String::new(),
            "Søren".into(),
            peer_id[1..].to_string(),
            format!("{peer_id}0"),
            format!(" {peer_id}"),
        ] {
            assert!(!validate_peer_id(invalid.clone()), "{invalid:?}");
        }
    }
}
