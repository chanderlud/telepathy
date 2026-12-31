use crate::harness::{
    DEFAULT_SAMPLE_RATE, PendingAcceptProbe, SESSION_ALPN, assert_no_busy_end,
    assert_no_call_ended_before_connected, bind_scripted_peer, build_client,
    build_client_with_accept_probe, call_state_snapshot, init_test_tracing, open_scripted_session,
    shared_address_lookup, shared_relay_map, wait_for_connected, wait_for_initial_sessions,
    wait_for_sessions,
};
use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CodecConfig, Contact, SessionStatus};

#[tokio::test(flavor = "multi_thread")]
async fn memory_address_lookup_resolves_peer_over_relay() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let lookup = shared_address_lookup();

    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("lookup-client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("lookup-client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_b = PendingAcceptProbe::default();

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
    )
    .await;

    let client_b = build_client_with_accept_probe(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;

    assert!(
        lookup.get_endpoint_info(contact_a.get_peer_id()).is_some(),
        "shared MemoryLookup must contain an entry for client-a after bind"
    );
    assert!(
        lookup.get_endpoint_info(contact_b.get_peer_id()).is_some(),
        "shared MemoryLookup must contain an entry for client-b after bind"
    );

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;

    client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("bob should match the pending incoming call");

    wait_for_connected(&call_states_a, "alice").await;
    wait_for_connected(&call_states_b, "bob").await;
    accept_probe_b.wait_cancelled().await;

    let states_a = call_state_snapshot(&call_states_a);
    let states_b = call_state_snapshot(&call_states_b);
    assert_no_busy_end(&states_a, "alice");
    assert_no_busy_end(&states_b, "bob");
    assert_no_call_ended_before_connected(&states_a, "alice");
    assert_no_call_ended_before_connected(&states_b, "bob");

    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

/// The contact's device refuses every connection. The dial tries five times and is given
/// up, so the contact is shown offline and not dialed for ever.
#[tokio::test(flavor = "multi_thread")]
async fn a_dial_that_is_refused_every_time_is_given_up_after_five_attempts() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let refusing = bind_scripted_peer(relay_map, SecretKey::generate()).await;
    refusing.online().await;
    shared_address_lookup().add_endpoint_info(refusing.addr());
    let refusing_id = refusing.id();
    let contact = Contact::new("Fernanda Araújo".into(), refusing_id.to_string()).unwrap();
    let refuser = {
        let refusing = refusing.clone();
        tokio::spawn(async move {
            while let Some(incoming) = refusing.accept().await {
                incoming.refuse();
            }
        })
    };
    let client = build_client(
        relay_map,
        SecretKey::generate(),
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

    client.telepathy.try_start_session(&contact).await.unwrap();
    tokio::time::timeout(
        Duration::from_secs(30),
        client
            .session_status_probe
            .wait_for(refusing_id.as_bytes(), SessionStatus::Inactive),
    )
    .await
    .expect("the dial is given up");
    let peer = refusing_id.to_string();
    let logged = |event| crate::harness::log_lines_containing(&[event, &peer]).len();
    let (failed_with_another_to_follow, given_up) =
        (logged("connect_failed"), logged("connect_abandoned"));
    client.telepathy.shutdown().await;
    refusing.close().await;
    refuser.abort();

    assert_eq!((failed_with_another_to_follow, given_up), (4, 1));
}

/// The contact's device has no direct path, so its session runs through a relay. The
/// frontend shows that, with the relay's name where a direct session has an address.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_through_a_relay_is_shown_as_relayed_under_the_relays_name() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let key = SecretKey::generate();
    let client_id = key.public();
    let relay_only_key = SecretKey::generate();
    let relay_only_id = relay_only_key.public();
    let contact = Contact::new("Nilufar Rashidova".into(), relay_only_id.to_string()).unwrap();
    let client = build_client(
        relay_map,
        key,
        vec![contact],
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
    let relay_only = Endpoint::builder(presets::Empty)
        .secret_key(relay_only_key)
        .crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .alpns(vec![SESSION_ALPN.to_vec()])
        .relay_mode(RelayMode::Custom(relay_map.clone()))
        .ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify())
        .clear_ip_transports()
        .bind()
        .await
        .unwrap();
    relay_only.online().await;
    let relay = relay_only.addr().relay_urls().next().unwrap().clone();
    let through_relay = EndpointAddr::new(client_id).with_relay_url(relay.clone());

    let _session = open_scripted_session(&relay_only, through_relay).await;
    let connected = SessionStatus::Connected {
        relayed: false,
        remote_address: String::new(),
    };
    client
        .session_status_probe
        .wait_for(relay_only_id.as_bytes(), connected)
        .await;
    let shown = client.session_status_probe.status(relay_only_id.as_bytes());
    client.telepathy.shutdown().await;
    relay_only.close().await;

    let relay_name = format!("{}:{}", relay.host_str().unwrap(), relay.port().unwrap());
    assert!(
        matches!(
            &shown,
            Some(SessionStatus::Connected { relayed: true, remote_address }) if *remote_address == relay_name
        ),
        "{shown:?} for a session through {relay_name}"
    );
}

/// The frontend shows a contact as connecting from its request on, so it needs an answer
/// also when the contact is connected already.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_for_a_connected_contact_reports_its_session_again() {
    init_test_tracing();
    let (key_a, key_b) = (SecretKey::generate(), SecretKey::generate());
    let contact_a = Contact::new("Aoife Byrne".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Władysław".into(), key_b.public().to_string()).unwrap();
    let client = async |key, contact: &Contact| {
        let host = MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        );
        let codec_config = CodecConfig::new(true, true, 5.0);
        let contacts = vec![contact.clone()];
        build_client(
            shared_relay_map(),
            key,
            contacts,
            &codec_config,
            host,
            Arc::default(),
        )
        .await
    };
    let client_a = client(key_a, &contact_b).await;
    let client_b = client(key_b, &contact_a).await;
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    let peer_b = contact_b.get_peer_id();
    let statuses = &client_a.session_status_probe;
    let reports =
        |count, within| statuses.wait_for_connected_count(peer_b.as_bytes(), count, within);
    // The path can still change shortly after the start, which is reported too.
    let mut settled = reports(1, Duration::from_secs(5)).await;
    while reports(settled + 1, Duration::from_millis(2_500)).await > settled {
        settled += 1;
    }
    let session = client_a.telepathy.session_id(&peer_b).await;
    let dials = statuses.connecting_count(peer_b.as_bytes());

    client_a.telepathy.start_session(&contact_b).await;

    let answered = reports(settled + 1, Duration::from_secs(5)).await;
    assert_eq!(answered, settled + 1, "the request is not answered");
    assert_eq!(client_a.telepathy.session_id(&peer_b).await, session);
    assert_eq!(statuses.connecting_count(peer_b.as_bytes()), dials);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
