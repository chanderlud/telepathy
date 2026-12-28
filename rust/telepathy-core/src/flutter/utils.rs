use crate::types::{DartError, IDENTITY_KEY_LENGTH_MESSAGE};
use flutter_rust_bridge::frb;
use iroh::{PublicKey, SecretKey};
use std::hash::{DefaultHasher, Hash, Hasher};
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
    let mut acc = 0;

    for peer in peers {
        if let Ok(peer) = PublicKey::from_str(&peer) {
            let mut hasher = DefaultHasher::new();
            peer.hash(&mut hasher);
            acc ^= hasher.finish();
        } else {
            return Err(DartError::from(peer));
        }
    }

    Ok(format!("room-{}", acc))
}

#[frb(sync)]
pub fn validate_peer_id(peer_id: String) -> bool {
    PublicKey::from_str(&peer_id).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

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
