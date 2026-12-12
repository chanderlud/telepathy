use super::common::{
    DEFAULT_SAMPLE_RATE, build_client_with_lookup_contacts, shared_address_lookup, shared_relay_map,
};
use iroh::endpoint::{ConnectingError, Connection, ConnectionError, presets};
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use rustls::crypto::aws_lc_rs::{self, kx_group};
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CodecConfig, Contact, SessionStatus};
use tokio::time::timeout;

const SESSION_ALPN: &[u8] = b"telepathy/session/2";

async fn assert_hybrid_required(result: Result<Connection, ConnectingError>) {
    // The close frame can arrive before or after iroh returns the connection.
    let error = match result {
        Ok(connection) => connection.closed().await,
        Err(ConnectingError::ConnectionError { source, .. }) => source,
        Err(error) => panic!("unexpected handshake error: {error}"),
    };
    let ConnectionError::ApplicationClosed(close) = error else {
        panic!("expected peer-policy rejection, got {error}");
    };
    assert_eq!(close.reason.as_ref(), b"X25519MLKEM768 required");
}

#[tokio::test(flavor = "multi_thread")]
async fn classical_peer_is_rejected_in_both_roles_over_classical_relay() {
    let relays = shared_relay_map();
    // The local relay uses ring (classical TLS). Removing IP transports on one
    // endpoint forces both peer connections through that relay.
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = vec![kx_group::X25519];
    let classical = Endpoint::builder(presets::Empty)
        .crypto_provider(Arc::new(provider))
        .clear_ip_transports()
        .relay_mode(RelayMode::Custom(relays.clone()))
        .ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify())
        .alpns(vec![SESSION_ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let identity = SecretKey::generate();
    let peer_id = identity.public();
    let classical_id = classical.id();
    let contact = Contact::new("Classical peer".into(), classical_id.to_string()).unwrap();

    timeout(Duration::from_secs(20), async {
        classical.online().await;
        shared_address_lookup().add_endpoint_info(classical.addr());
        let client = build_client_with_lookup_contacts(
            relays,
            identity,
            vec![contact.clone()],
            &CodecConfig::new(true, true, 5.0),
            MockAudioHost::new(
                MockAudioInput::default(),
                DEFAULT_SAMPLE_RATE,
                MockAudioOutput,
                DEFAULT_SAMPLE_RATE,
            ),
            Default::default(),
        )
        .await;

        let relay = classical.addr().relay_urls().next().unwrap().clone();
        let remote = EndpointAddr::new(peer_id).with_relay_url(relay);
        let dial = classical
            .connect_with_opts(remote, SESSION_ALPN, Default::default())
            .await
            .unwrap();
        assert_hybrid_required(dial.await).await;

        client.telepathy.try_start_session(&contact).await.unwrap();
        let incoming = classical.accept().await.unwrap();
        assert_hybrid_required(incoming.await).await;
        client
            .session_status_probe
            .wait_for(classical_id.as_bytes(), SessionStatus::Inactive)
            .await;
        assert_eq!(
            client.contact_lookup_probe.count(classical_id.as_bytes()),
            0
        );
        let error = client
            .telepathy
            .start_call(&contact)
            .await
            .expect_err("a rejected peer must not have a callable session");
        assert_eq!(error.to_string(), "No session found for contact");

        client.telepathy.shutdown().await;
        classical.close().await;
    })
    .await
    .expect("classical relay should work and both peer roles should reject classical TLS");
}
