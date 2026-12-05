//! Session encryption: what a connection negotiated and whether local policy accepts it.
//!
//! Policy is enforced after the TLS handshake instead of by trimming the offered key
//! exchange groups. When the side being dialed has no group in common with the dialer,
//! the dialer only sees a timeout; completing the handshake and closing with
//! [`POST_QUANTUM_REQUIRED`] lets both sides report the actual reason. TLS 1.3 signs the
//! handshake transcript, so an attacker cannot strip ML-KEM from two capable peers, and
//! no application data is exchanged before the check.

use crate::types::{SessionRefusal, SessionSecurity, SessionStatus};
use iroh::endpoint::{Connection, ConnectionError, VarInt};
use rustls::{CipherSuite, NamedGroup};

/// QUIC application close code for a session refused by a post-quantum policy.
pub(crate) const POST_QUANTUM_REQUIRED: u32 = 0x5051;
pub(crate) const POST_QUANTUM_REQUIRED_REASON: &[u8] = b"post-quantum key exchange required";

/// Reads the negotiated key exchange from the connection's TLS handshake.
pub(crate) fn session_security(connection: &Connection) -> SessionSecurity {
    // `noq` must resolve to the same crate instance iroh uses, otherwise this downcast
    // fails and every session reads as "unknown" (and is refused under a PQ policy).
    let group = connection
        .handshake_data()
        .and_then(|data| data.downcast::<noq::crypto::rustls::HandshakeData>().ok())
        .and_then(|data| data.negotiated_key_exchange_group);

    SessionSecurity {
        key_exchange: group.map_or_else(|| "unknown".to_string(), |group| format!("{group:?}")),
        post_quantum: group.is_some_and(is_post_quantum),
        cipher_suite: format!("{:?}", session_cipher_suite()),
    }
}

/// Whether the key exchange group includes ML-KEM, alone or as a hybrid.
fn is_post_quantum(group: NamedGroup) -> bool {
    matches!(
        group,
        NamedGroup::X25519MLKEM768
            | NamedGroup::secp256r1MLKEM768
            | NamedGroup::MLKEM512
            | NamedGroup::MLKEM768
            | NamedGroup::MLKEM1024
    )
}

/// The TLS 1.3 cipher suite Telepathy sessions use.
///
/// noq does not report the negotiated suite, so it is derived from configuration: a
/// rustls server picks the first suite in the client's preference list that it supports,
/// and both Telepathy providers (aws-lc-rs on native, ring on web) list and support
/// AES-256-GCM first.
fn session_cipher_suite() -> CipherSuite {
    cfg_if::cfg_if! {
        if #[cfg(target_family = "wasm")] {
            rustls::crypto::ring::DEFAULT_CIPHER_SUITES[0].suite()
        } else {
            rustls::crypto::aws_lc_rs::DEFAULT_CIPHER_SUITES[0].suite()
        }
    }
}

/// Whether the peer closed this connection because it requires post-quantum key exchange.
fn closed_by_peer_policy(connection: &Connection) -> bool {
    matches!(
        connection.close_reason(),
        Some(ConnectionError::ApplicationClosed(close))
            if close.error_code == VarInt::from_u32(POST_QUANTUM_REQUIRED)
    )
}

/// The status to report once a session's connection has ended.
///
/// A session that the local policy now rejects is reported as refused even when it ended
/// for another reason, because reconnecting would be refused the same way.
pub(crate) fn ended_session_status(
    connection: &Connection,
    security: &SessionSecurity,
    require_post_quantum: bool,
) -> SessionStatus {
    if closed_by_peer_policy(connection) {
        SessionStatus::Refused {
            refusal: SessionRefusal::PeerRequiresPostQuantum,
        }
    } else if require_post_quantum && !security.post_quantum {
        SessionStatus::Refused {
            refusal: SessionRefusal::NotPostQuantum {
                key_exchange: security.key_exchange.clone(),
            },
        }
    } else {
        SessionStatus::Inactive
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hybrid_and_pure_ml_kem_groups_are_post_quantum() {
        for group in [
            NamedGroup::X25519MLKEM768,
            NamedGroup::secp256r1MLKEM768,
            NamedGroup::MLKEM768,
            NamedGroup::MLKEM1024,
        ] {
            assert!(is_post_quantum(group), "{group:?} should be post-quantum");
        }
    }

    #[test]
    fn classical_groups_are_not_post_quantum() {
        for group in [
            NamedGroup::X25519,
            NamedGroup::secp256r1,
            NamedGroup::secp384r1,
            NamedGroup::Unknown(0x11ed),
        ] {
            assert!(!is_post_quantum(group), "{group:?} should be classical");
        }
    }

    #[test]
    fn group_names_match_iana_registry_spelling() {
        // The Flutter UI maps these names to labels, so their spelling is part of the API.
        assert_eq!(
            format!("{:?}", NamedGroup::X25519MLKEM768),
            "X25519MLKEM768"
        );
        assert_eq!(format!("{:?}", NamedGroup::X25519), "X25519");
        assert_eq!(
            format!("{:?}", session_cipher_suite()),
            "TLS13_AES_256_GCM_SHA384"
        );
    }
}
