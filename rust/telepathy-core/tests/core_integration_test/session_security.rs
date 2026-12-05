//! Session encryption: negotiated key exchange reporting and the post-quantum policy.
//!
//! The classical peer is a bare iroh endpoint that offers exactly the key exchange groups
//! of Telepathy's web build (rustls' ring provider): X25519, P-256 and P-384. It stands in
//! for a web client, which cannot run inside this test binary.

use super::common::{
    DEFAULT_SAMPLE_RATE, any_connected, build_client, build_client_with_lookup_contacts,
    init_test_tracing, shared_address_lookup, shared_relay_map, wait_for_sessions,
};
use iroh::endpoint::{Connection, ConnectionError, VarInt, presets};
use iroh::{Endpoint, RelayMap, RelayMode, SecretKey};
use rustls::crypto::aws_lc_rs::{self, kx_group};
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{
    CodecConfig, Contact, EncryptionPolicy, SessionRefusal, SessionSecurity, SessionStatus,
};
use tokio::time::timeout;

/// Telepathy's session ALPN; `telepathy_core::internal::ALPN` is private.
const SESSION_ALPN: &[u8] = b"telepathy/session/2";
/// Close code and reason a strict Telepathy peer sends when it refuses a session.
const POST_QUANTUM_REQUIRED: u32 = 0x5051;
const POST_QUANTUM_REQUIRED_REASON: &str = "post-quantum key exchange required";

fn mock_host() -> MockAudioHost<MockAudioInput, MockAudioOutput> {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

fn contact(nickname: &str, key: &SecretKey) -> Contact {
    Contact::new(nickname.to_string(), key.public().to_string()).expect("valid contact")
}

/// An endpoint that negotiates like the web build: no ML-KEM groups on offer.
async fn classical_peer(relay_map: &RelayMap, identity: SecretKey) -> Endpoint {
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = vec![kx_group::X25519, kx_group::SECP256R1, kx_group::SECP384R1];

    let endpoint = Endpoint::builder(presets::Empty)
        .secret_key(identity)
        .alpns(vec![SESSION_ALPN.to_vec()])
        .relay_mode(RelayMode::Custom(relay_map.clone()))
        .ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify())
        .address_lookup(shared_address_lookup().clone())
        .crypto_provider(Arc::new(provider))
        .bind()
        .await
        .expect("classical peer binds");
    timeout(Duration::from_secs(30), endpoint.online())
        .await
        .expect("classical peer reaches the relay");
    shared_address_lookup().add_endpoint_info(endpoint.addr());
    endpoint
}

/// Waits for the peer to close `connection` and returns its application close code and reason.
async fn peer_close(connection: &Connection) -> (VarInt, String) {
    let error = timeout(Duration::from_secs(15), connection.closed())
        .await
        .expect("the peer closes the connection promptly");
    match error {
        ConnectionError::ApplicationClosed(close) => (
            close.error_code,
            String::from_utf8_lossy(&close.reason).into_owned(),
        ),
        other => panic!("expected an application close, got {other:?}"),
    }
}

fn connected_security(status: Option<SessionStatus>) -> SessionSecurity {
    match status {
        Some(SessionStatus::Connected { security, .. }) => security,
        other => panic!("expected a Connected status, got {other:?}"),
    }
}

fn assert_refused_locally(status: Option<SessionStatus>, expected_key_exchange: &str) {
    match status {
        Some(SessionStatus::Refused {
            refusal: SessionRefusal::NotPostQuantum { key_exchange },
        }) => assert_eq!(key_exchange, expected_key_exchange),
        other => panic!("expected a local post-quantum refusal, got {other:?}"),
    }
}

fn refused() -> SessionStatus {
    SessionStatus::Refused {
        refusal: SessionRefusal::PeerRequiresPostQuantum,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn native_sessions_report_hybrid_post_quantum_security() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_ana = SecretKey::generate();
    let key_kenji = SecretKey::generate();
    let ana = contact("Ana Lima", &key_ana);
    let kenji = contact("Kenji Ōkubo", &key_kenji);
    let kenji_id = key_kenji.public();

    let client_ana = build_client(
        relay_map,
        key_ana,
        vec![kenji.clone()],
        &codec_config,
        mock_host(),
        Default::default(),
    )
    .await;
    let client_kenji = build_client(
        relay_map,
        key_kenji,
        vec![ana.clone()],
        &codec_config,
        mock_host(),
        Default::default(),
    )
    .await;

    client_ana.telepathy.start_session(&kenji).await;
    client_kenji.telepathy.start_session(&ana).await;
    wait_for_sessions(&client_ana, &kenji, &client_kenji, &ana).await;
    let probe = &client_ana.session_status_probe;
    probe.wait_for(kenji_id.as_bytes(), any_connected()).await;

    let security = connected_security(probe.status(kenji_id.as_bytes()));
    assert_eq!(security.key_exchange, "X25519MLKEM768");
    assert!(security.post_quantum);
    assert_eq!(security.cipher_suite, "TLS13_AES_256_GCM_SHA384");

    let details = client_ana.telepathy.connection_details().await;
    let session = details
        .iter()
        .find(|details| details.peer_id == kenji_id.to_string())
        .expect("connection details include the live session");
    assert_eq!(session.security, security);
    assert!(!session.paths.is_empty(), "a live session has paths");
    assert!(
        session.paths.iter().any(|path| path.selected),
        "one path carries application data: {:?}",
        session.paths
    );
    assert!(session.paths.iter().any(|path| path.sent_packets > 0));
    assert!(session.paths.iter().all(|path| !path.address.is_empty()));

    // Tightening the policy keeps sessions that already use a hybrid key exchange.
    client_ana
        .telepathy
        .set_encryption_policy(EncryptionPolicy::RequirePostQuantum);
    let before = probe.connected_count(kenji_id.as_bytes());
    let after = probe
        .wait_for_connected_count(kenji_id.as_bytes(), before + 2, Duration::from_secs(10))
        .await;
    assert!(after >= before + 2, "monitor kept reporting Connected");
    assert!(matches!(
        probe.status(kenji_id.as_bytes()),
        Some(SessionStatus::Connected { .. })
    ));

    client_ana.telepathy.shutdown().await;
    client_kenji.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn post_quantum_only_refuses_incoming_classical_peer() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_ana = SecretKey::generate();
    let key_web = SecretKey::generate();
    let ana_id = key_ana.public();
    let web_id = key_web.public();
    let web_peer = classical_peer(relay_map, key_web.clone()).await;

    // The contact is known for admission but not dialed at startup.
    let client_ana = build_client_with_lookup_contacts(
        relay_map,
        key_ana,
        vec![contact("Kenji (web)", &key_web)],
        &codec_config,
        mock_host(),
        Default::default(),
    )
    .await;
    client_ana
        .telepathy
        .set_encryption_policy(EncryptionPolicy::RequirePostQuantum);

    let connection = timeout(
        Duration::from_secs(30),
        web_peer.connect(ana_id, SESSION_ALPN),
    )
    .await
    .expect("dial does not hang")
    .expect("the handshake completes; policy is enforced after it");

    let (code, reason) = peer_close(&connection).await;
    assert_eq!(code, VarInt::from_u32(POST_QUANTUM_REQUIRED));
    assert_eq!(reason, POST_QUANTUM_REQUIRED_REASON);

    let probe = &client_ana.session_status_probe;
    probe.wait_for(web_id.as_bytes(), refused()).await;
    assert_refused_locally(probe.status(web_id.as_bytes()), "X25519");
    assert!(
        client_ana
            .telepathy
            .inner
            .session_states
            .read()
            .await
            .get(&web_id)
            .is_none(),
        "a refused connection never becomes a session"
    );
    assert!(client_ana.telepathy.connection_details().await.is_empty());

    client_ana.telepathy.shutdown().await;
    web_peer.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn post_quantum_only_refuses_outgoing_dial_to_classical_peer() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_ana = SecretKey::generate();
    let key_web = SecretKey::generate();
    let web_id = key_web.public();
    let web = contact("Kenji (web)", &key_web);
    let web_peer = classical_peer(relay_map, key_web.clone()).await;

    let accepted = tokio::spawn({
        let web_peer = web_peer.clone();
        async move {
            let incoming = web_peer.accept().await.expect("an incoming dial");
            let connection = incoming
                .accept()
                .expect("accepts")
                .await
                .expect("the handshake completes");
            peer_close(&connection).await
        }
    });

    let client_ana = build_client_with_lookup_contacts(
        relay_map,
        key_ana,
        vec![web.clone()],
        &codec_config,
        mock_host(),
        Default::default(),
    )
    .await;
    client_ana
        .telepathy
        .set_encryption_policy(EncryptionPolicy::RequirePostQuantum);
    client_ana.telepathy.start_session(&web).await;

    let (code, reason) = timeout(Duration::from_secs(60), accepted)
        .await
        .expect("the dial reaches the classical peer")
        .expect("accept task");
    assert_eq!(code, VarInt::from_u32(POST_QUANTUM_REQUIRED));
    assert_eq!(reason, POST_QUANTUM_REQUIRED_REASON);

    let probe = &client_ana.session_status_probe;
    probe.wait_for(web_id.as_bytes(), refused()).await;
    assert_refused_locally(probe.status(web_id.as_bytes()), "X25519");

    client_ana.telepathy.shutdown().await;
    web_peer.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tightening_policy_closes_live_classical_session() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_ana = SecretKey::generate();
    let key_web = SecretKey::generate();
    let ana_id = key_ana.public();
    let web_id = key_web.public();
    let web_peer = classical_peer(relay_map, key_web.clone()).await;

    let client_ana = build_client_with_lookup_contacts(
        relay_map,
        key_ana,
        vec![contact("Kenji (web)", &key_web)],
        &codec_config,
        mock_host(),
        Default::default(),
    )
    .await;

    // The default policy accepts the classical peer and labels the session as such.
    let connection = timeout(
        Duration::from_secs(30),
        web_peer.connect(ana_id, SESSION_ALPN),
    )
    .await
    .expect("dial does not hang")
    .expect("handshake completes");
    let probe = &client_ana.session_status_probe;
    probe.wait_for(web_id.as_bytes(), any_connected()).await;
    let security = connected_security(probe.status(web_id.as_bytes()));
    assert_eq!(security.key_exchange, "X25519");
    assert!(!security.post_quantum);
    let details = client_ana.telepathy.connection_details().await;
    assert_eq!(details.len(), 1);
    assert!(!details[0].security.post_quantum);

    client_ana
        .telepathy
        .set_encryption_policy(EncryptionPolicy::RequirePostQuantum);

    let (code, reason) = peer_close(&connection).await;
    assert_eq!(code, VarInt::from_u32(POST_QUANTUM_REQUIRED));
    assert_eq!(reason, POST_QUANTUM_REQUIRED_REASON);
    probe.wait_for(web_id.as_bytes(), refused()).await;
    assert_refused_locally(probe.status(web_id.as_bytes()), "X25519");

    client_ana.telepathy.shutdown().await;
    web_peer.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn refusal_by_a_strict_peer_is_reported_as_such() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_ana = SecretKey::generate();
    let key_strict = SecretKey::generate();
    let strict_id = key_strict.public();
    let strict = contact("Priya Shankar-Nuñez", &key_strict);
    // Offers only classical groups, then closes the way a strict Telepathy peer does.
    let strict_peer = classical_peer(relay_map, key_strict.clone()).await;

    let refusing = tokio::spawn({
        let strict_peer = strict_peer.clone();
        async move {
            let incoming = strict_peer.accept().await.expect("an incoming dial");
            let connection = incoming
                .accept()
                .expect("accepts")
                .await
                .expect("the handshake completes");
            connection.close(
                VarInt::from_u32(POST_QUANTUM_REQUIRED),
                POST_QUANTUM_REQUIRED_REASON.as_bytes(),
            );
            // keep the endpoint alive until the close has been delivered
            let _ = timeout(Duration::from_secs(5), connection.closed()).await;
        }
    });

    let client_ana = build_client_with_lookup_contacts(
        relay_map,
        key_ana,
        vec![strict.clone()],
        &codec_config,
        mock_host(),
        Default::default(),
    )
    .await;
    client_ana.telepathy.start_session(&strict).await;

    let probe = &client_ana.session_status_probe;
    probe.wait_for(strict_id.as_bytes(), refused()).await;
    assert!(
        matches!(
            probe.status(strict_id.as_bytes()),
            Some(SessionStatus::Refused {
                refusal: SessionRefusal::PeerRequiresPostQuantum
            })
        ),
        "got {:?}",
        probe.status(strict_id.as_bytes())
    );

    refusing.await.expect("refusing peer task");
    client_ana.telepathy.shutdown().await;
    strict_peer.close().await;
}
