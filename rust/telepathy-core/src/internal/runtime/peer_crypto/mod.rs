#[cfg(not(target_family = "wasm"))]
use iroh::endpoint::{AfterHandshakeOutcome, Connection, EndpointHooks, VarInt};
use rustls::crypto::CryptoProvider;

#[cfg(target_family = "wasm")]
pub(super) use browser_peer_crypto_provider as peer_crypto_provider;

/// Iroh shares a TLS provider with relay and discovery HTTPS. Enforce the
/// peer-only policy after TLS, before iroh hands either role to the session manager.
#[cfg(not(target_family = "wasm"))]
#[derive(Debug)]
pub(super) struct RequireHybridPeerKx;

#[cfg(not(target_family = "wasm"))]
impl EndpointHooks for RequireHybridPeerKx {
    async fn after_handshake(&self, connection: &Connection) -> AfterHandshakeOutcome {
        let group = connection
            .handshake_data()
            .and_then(|data| {
                data.downcast::<noq_proto::crypto::rustls::HandshakeData>()
                    .ok()
            })
            .and_then(|data| data.negotiated_key_exchange_group);
        if group == Some(rustls::NamedGroup::X25519MLKEM768) {
            AfterHandshakeOutcome::Accept
        } else {
            tracing::warn!(event = "peer_key_exchange_rejected", peer.id = %connection.remote_id(), ?group);
            AfterHandshakeOutcome::Reject {
                error_code: VarInt::from_u32(1),
                reason: b"X25519MLKEM768 required".to_vec(),
            }
        }
    }
}

#[cfg(any(target_family = "wasm", test))]
pub(super) fn browser_peer_crypto_provider() -> CryptoProvider {
    // rustls-pure runs on browser WASM and has the hybrid key exchange, but its
    // cipher suites lack QUIC packet protection, so take those from ring.
    let pure = rustls_pure::provider();
    let mut kx_groups = pure.kx_groups.clone();
    kx_groups.retain(|group| group.name() == rustls::NamedGroup::X25519MLKEM768);
    CryptoProvider {
        cipher_suites: rustls::crypto::ring::DEFAULT_CIPHER_SUITES.to_vec(),
        kx_groups,
        ..pure
    }
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn peer_crypto_provider() -> CryptoProvider {
    use rustls::crypto::aws_lc_rs::{self, kx_group};

    // iroh also uses this provider for HTTPS to relays and discovery services.
    // Peer admission checks the negotiated group before opening any streams.
    CryptoProvider {
        kx_groups: vec![
            kx_group::X25519MLKEM768,
            kx_group::X25519,
            kx_group::SECP256R1,
            kx_group::SECP384R1,
        ],
        ..aws_lc_rs::default_provider()
    }
}

#[cfg(test)]
#[cfg(not(target_family = "wasm"))]
mod tests;
