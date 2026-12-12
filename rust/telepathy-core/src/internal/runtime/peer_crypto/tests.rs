use super::{browser_peer_crypto_provider, peer_crypto_provider};
use crate::internal::ALPN;
use iroh::endpoint::{ConnectingError, Connection, ConnectionError, QuicTransportConfig, presets};
use iroh::{Endpoint, EndpointAddr, PublicKey, SecretKey};
use noq_proto::crypto::rustls::HandshakeData;
use rustls::crypto::{CryptoProvider, aws_lc_rs, ring};
use rustls::{CertificateError, NamedGroup, PeerIncompatible};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;

async fn endpoint(provider: CryptoProvider) -> Endpoint {
    Endpoint::builder(presets::Empty)
        .crypto_provider(Arc::new(provider))
        // QUIC can drop an early TLS alert before a return path is established.
        // Bound the dialer's idle wait when the listener has rejected the hello.
        .transport_config(
            QuicTransportConfig::builder()
                .max_idle_timeout(Some(Duration::from_secs(3).try_into().unwrap()))
                .build(),
        )
        .clear_ip_transports()
        .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .unwrap()
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap()
}

type Handshake = Result<Connection, ConnectingError>;

async fn handshake(
    client: &Endpoint,
    server: &Endpoint,
    expected_peer: PublicKey,
    alpn: &[u8],
) -> (Handshake, Handshake) {
    let remote = EndpointAddr::new(expected_peer).with_ip_addr(server.bound_sockets()[0]);
    let dial = client
        .connect_with_opts(remote, alpn, Default::default())
        .await
        .unwrap();
    timeout(Duration::from_secs(15), async {
        tokio::join!(dial, async { server.accept().await.unwrap().await })
    })
    .await
    .expect("both sides of the loopback handshake should finish")
}

async fn assert_hybrid_session(client: CryptoProvider, server: CryptoProvider) {
    let (client, server) = tokio::join!(endpoint(client), endpoint(server));
    let (outbound, inbound) = handshake(&client, &server, server.id(), ALPN).await;
    let (outbound, inbound) = (outbound.unwrap(), inbound.unwrap());
    assert_eq!(outbound.remote_id(), server.id());
    assert_eq!(inbound.remote_id(), client.id());
    for conn in [&outbound, &inbound] {
        let data = conn
            .handshake_data()
            .unwrap()
            .downcast::<HandshakeData>()
            .unwrap();
        assert_eq!(
            data.negotiated_key_exchange_group,
            Some(NamedGroup::X25519MLKEM768)
        );
    }
    let message = b"Can you hear me?";
    let mut tx = outbound.open_uni().await.unwrap();
    tx.write_all(message).await.unwrap();
    tx.finish().unwrap();
    let mut rx = inbound.accept_uni().await.unwrap();
    assert_eq!(rx.read_to_end(message.len()).await.unwrap(), message);
}

#[tokio::test]
async fn browser_to_browser_negotiates_hybrid() {
    let browser = browser_peer_crypto_provider();
    assert_eq!(
        browser.kx_groups.len(),
        1,
        "browser must offer only the hybrid group"
    );
    assert_hybrid_session(browser, browser_peer_crypto_provider()).await;
}

#[tokio::test]
async fn desktop_to_browser_negotiates_hybrid() {
    assert_hybrid_session(peer_crypto_provider(), browser_peer_crypto_provider()).await;
}

#[tokio::test]
async fn browser_to_desktop_negotiates_hybrid() {
    assert_hybrid_session(browser_peer_crypto_provider(), peer_crypto_provider()).await;
}

// Inspect the rejecting endpoint's local rustls cause. A timeout on the dialer
// alone would also happen if the peers had never reached one another.
fn assert_tls_error(result: Handshake, expected: rustls::Error) {
    let error = result.unwrap_err();
    let ConnectingError::ConnectionError {
        source: ConnectionError::TransportError(ref transport),
        ..
    } = error
    else {
        panic!("expected local TLS rejection, got {error}")
    };
    assert_eq!(
        transport
            .crypto
            .as_deref()
            .and_then(|e| e.downcast_ref::<rustls::Error>()),
        Some(&expected)
    );
}

async fn assert_no_common_group(client: CryptoProvider, server: CryptoProvider) {
    let (client, server) = tokio::join!(endpoint(client), endpoint(server));
    let (outbound, inbound) = handshake(&client, &server, server.id(), ALPN).await;
    assert_tls_error(
        inbound,
        rustls::Error::PeerIncompatible(PeerIncompatible::NoKxGroupsInCommon),
    );
    outbound.expect_err("the dialer must not establish a session");
}

/// A browser build from before the hybrid requirement: ring's classical groups only.
fn classical_browser() -> CryptoProvider {
    CryptoProvider {
        kx_groups: ring::ALL_KX_GROUPS.to_vec(),
        ..browser_peer_crypto_provider()
    }
}

#[tokio::test]
async fn browser_listener_rejects_a_classical_client() {
    assert_no_common_group(classical_browser(), browser_peer_crypto_provider()).await;
}

#[tokio::test]
async fn browser_dialer_rejects_a_classical_server() {
    assert_no_common_group(browser_peer_crypto_provider(), classical_browser()).await;
}

#[tokio::test]
async fn pure_mlkem_does_not_satisfy_hybrid_policy() {
    let mut pure_kem = aws_lc_rs::default_provider();
    pure_kem.kx_groups = vec![aws_lc_rs::kx_group::MLKEM768];
    assert_no_common_group(pure_kem, browser_peer_crypto_provider()).await;
}

#[tokio::test]
async fn browser_dialer_rejects_the_wrong_peer_identity() {
    let client = endpoint(browser_peer_crypto_provider()).await;
    let server = endpoint(browser_peer_crypto_provider()).await;
    let wrong_id = SecretKey::generate().public();
    let (outbound, inbound) = handshake(&client, &server, wrong_id, ALPN).await;
    assert_tls_error(
        outbound,
        rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer),
    );
    inbound.expect_err("identity mismatch must abort the handshake");
}

#[tokio::test]
async fn browser_listener_rejects_an_unknown_session_protocol() {
    let client = endpoint(browser_peer_crypto_provider()).await;
    let server = endpoint(browser_peer_crypto_provider()).await;
    let (outbound, inbound) =
        handshake(&client, &server, server.id(), b"telepathy/unsupported").await;
    assert_tls_error(inbound, rustls::Error::NoApplicationProtocol);
    outbound.expect_err("the dialer must not establish a session");
}

#[tokio::test]
async fn browser_dialer_observes_a_refused_connection() {
    let client = endpoint(browser_peer_crypto_provider()).await;
    let server = endpoint(browser_peer_crypto_provider()).await;
    let remote = EndpointAddr::new(server.id()).with_ip_addr(server.bound_sockets()[0]);
    let dial = client
        .connect_with_opts(remote, ALPN, Default::default())
        .await
        .unwrap();
    let (result, ()) = timeout(Duration::from_secs(15), async {
        tokio::join!(dial, async { server.accept().await.unwrap().refuse() })
    })
    .await
    .unwrap();
    let error = result.unwrap_err();
    let ConnectingError::ConnectionError {
        source: ConnectionError::ConnectionClosed(close),
        ..
    } = error
    else {
        panic!("expected the listener to refuse the connection, got {error}")
    };
    assert_eq!(
        close.error_code,
        noq_proto::TransportErrorCode::CONNECTION_REFUSED
    );
}
