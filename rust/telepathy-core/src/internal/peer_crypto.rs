#[cfg(not(target_family = "wasm"))]
use iroh::endpoint::{AfterHandshakeOutcome, Connection, EndpointHooks, VarInt};
use rustls::crypto::CryptoProvider;

#[cfg(target_family = "wasm")]
pub(super) use browser_peer_crypto_provider as peer_crypto_provider;

#[cfg(any(target_family = "wasm", test))]
pub(super) fn browser_peer_crypto_provider() -> CryptoProvider {
    // ring supplies the QUIC packet protection and browser RNG. Borrow just the
    // hybrid key exchange from rustls-pure, which also runs on browser WASM.
    let mut groups = rustls_pure::provider().kx_groups;
    groups.retain(|group| group.name() == rustls::NamedGroup::X25519MLKEM768);
    CryptoProvider {
        kx_groups: groups,
        ..rustls::crypto::ring::default_provider()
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

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use rustls::NamedGroup;

    #[test]
    fn browser_hybrid_only_group_agrees_with_browser_and_desktop_in_both_roles() {
        let browser = browser_peer_crypto_provider();
        let desktop = peer_crypto_provider();
        let [web] = browser.kx_groups.as_slice() else {
            panic!("the browser must offer exactly one key exchange group");
        };
        let native = desktop.kx_groups[0];
        assert_eq!(web.name(), NamedGroup::X25519MLKEM768);
        assert_eq!(native.name(), web.name());
        for (client, server) in [(*web, *web), (*web, native), (native, *web)] {
            let offer = client.start().unwrap();
            let response = server.start_and_complete(offer.pub_key()).unwrap();
            let secret = offer.complete(&response.pub_key).unwrap();
            assert!(secret.secret_bytes() == response.secret.secret_bytes());
        }
    }
}
