//! Rooms whose members the app reaches only through a relay that limits its rate, as the
//! public relays do.

use crate::common::{
    DEFAULT_SAMPLE_RATE, build_client_on, init_test_tracing, relay_only_network_config,
    wait_for_room_join_count, wait_for_room_leave_count,
};
use crate::room::lifecycle::{room_hash, room_offer};
use crate::scripted_peer::{ScriptedControl, ScriptedPeer};
use iroh::{EndpointAddr, RelayConfig, RelayMap, RelayUrl, SecretKey};
use iroh_relay::server::{
    CertConfig, ClientRateLimit, RelayConfig as RelayServerConfig, RelayUrls, Server, ServerConfig,
    TlsConfig, testing::self_signed_tls_certs_and_config,
};
use std::net::{Ipv4Addr, TcpListener};
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CodecConfig, Contact};
use tokio::time::{Instant, sleep, timeout};

/// About what the public relays allow. The room below sends four times as much.
const BYTES_PER_SECOND: u32 = 50_000;

/// Eight seconds at this rate. By then an answer would wait for about three seconds in a
/// queue that nothing limits.
const THROTTLED_BYTES: u64 = 400_000;

async fn run_limited_relay() -> (Server, RelayUrl) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind the relay");
    let (_certificates, server_config) = self_signed_tls_certs_and_config();
    let tls = TlsConfig::from_https_listener(listener, CertConfig::Manual { server_config })
        .expect("read the relay address");
    let url: RelayUrl = format!("https://{}", tls.https_bind_addr)
        .parse()
        .expect("parse the relay URL");
    let mut relay = RelayServerConfig::new((Ipv4Addr::LOCALHOST, 0));
    relay.tls = Some(tls);
    relay.relay_urls = Some(RelayUrls::new([url.clone()]).expect("use the relay URL"));
    relay.limits.client_rx = NonZeroU32::new(BYTES_PER_SECOND).map(ClientRateLimit::new);
    let mut config = ServerConfig::default();
    config.relay = Some(relay);
    let server = Server::spawn(config).await.expect("start the relay");
    (server, url)
}

async fn wait_until_throttled(relay: &Server) {
    let throttled = &relay.metrics().server.bytes_rx_ratelimited_total;
    timeout(Duration::from_secs(20), async {
        while throttled.get() < THROTTLED_BYTES {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the relay limits the sound of the room");
}

/// How long after now the last frame of sound arrives.
async fn last_sound_heard(member: &ScriptedPeer) -> Duration {
    let start = Instant::now();
    let mut last = Duration::ZERO;
    while timeout(Duration::from_secs(1), member.next_sound())
        .await
        .is_ok()
    {
        last = start.elapsed();
    }
    last
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_limits_the_app_delays_neither_the_sound_nor_the_answers_of_a_room() {
    const FIRST: u64 = 0x2800_0000_0000_0001;
    const SECOND: u64 = 0x2800_0000_0000_0002;
    init_test_tracing();
    let (relay, url) = run_limited_relay().await;
    let relays: RelayMap = RelayConfig::new(url.clone(), None).into();
    let mut keys = [(); 3].map(|()| SecretKey::generate());
    // The user yields when its own offer crosses one of a member.
    keys.sort_by_key(SecretKey::public);
    let room = keys.each_ref().map(SecretKey::public);
    let [user_key, amara_key, bjorn_key] = keys;
    let [user, amara_id, bjorn_id] = room;
    let contacts = vec![
        Contact::new("Amara Okafor".to_string(), amara_id.to_string()).unwrap(),
        Contact::new("Björn Åkesson".to_string(), bjorn_id.to_string()).unwrap(),
    ];
    let states = Arc::new(Mutex::new(Vec::new()));
    let client = build_client_on(
        &relay_only_network_config(&relays),
        user_key,
        contacts,
        &CodecConfig::new(false, false, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        states.clone(),
        Default::default(),
    )
    .await;
    let app = EndpointAddr::new(user).with_relay_url(url);
    let mut amara = ScriptedPeer::dial(&relays, amara_key, app.clone()).await;
    let mut bjorn = ScriptedPeer::dial(&relays, bjorn_key, app).await;
    client
        .telepathy
        .join_room(room.map(|member| member.to_string()).to_vec())
        .await
        .unwrap();
    let hash = room_hash(&room);
    amara.send(room_offer(hash, FIRST)).await;
    bjorn.send(room_offer(hash, FIRST)).await;
    let bjorn_id = bjorn_id.to_string();
    wait_for_room_join_count(&states, &amara_id.to_string(), 1).await;
    wait_for_room_join_count(&states, &bjorn_id, 1).await;
    wait_until_throttled(&relay).await;

    bjorn.hang_up().await;
    wait_for_room_leave_count(&states, &bjorn_id, 1).await;
    let offered = Instant::now();
    bjorn.send(room_offer(hash, SECOND)).await;
    loop {
        if let ScriptedControl::HelloAck { offer_id, .. } = bjorn.next_control().await
            && offer_id == SECOND
        {
            break;
        }
    }
    let answered = offered.elapsed();
    assert!(
        answered < Duration::from_millis(1500),
        "the member that came back got its answer after {answered:?}"
    );

    client.telepathy.set_muted(true);
    let (at_amara, at_bjorn) = tokio::join!(last_sound_heard(&amara), last_sound_heard(&bjorn));
    for (member, last) in [("Amara", at_amara), ("Björn", at_bjorn)] {
        assert!(
            last < Duration::from_secs(1),
            "{member} still heard the user {last:?} after the mute"
        );
    }
    client.telepathy.shutdown().await;
}
