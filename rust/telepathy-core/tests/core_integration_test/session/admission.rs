//! Who may open a session. The core decides from the contacts it was given with
//! the identity it runs, so neither a stalled frontend nor a prepared profile
//! switch has a say, and strangers cannot use up the room contacts need.

use crate::harness::*;
use iroh::endpoint::{ConnectionError, presets};
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use std::future::pending;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::TelepathyHandle;
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{CallState, CodecConfig, Contact, ScreenshareConfig};
use tokio::net::UdpSocket;
use tokio::sync::watch;
use tokio::time::{Instant, sleep, timeout};

/// How long any step may take once its trigger happened.
const BOUND: Duration = Duration::from_secs(10);
/// `MAX_INCOMING_HANDSHAKES` in `runtime/manager/iteration/mod.rs`.
const MAX_INCOMING_HANDSHAKES: usize = 64;

type Host = MockAudioHost<MockAudioInput, MockAudioOutput>;

struct Client {
    handle: RecordingTelepathyHandle<Host>,
    call_states: Arc<Mutex<Vec<CallState>>>,
}

impl Client {
    /// A client whose manager has not started yet.
    fn new(mut callbacks: RecordingEvents) -> Self {
        init_test_tracing();
        let call_states = Arc::new(Mutex::new(Vec::new()));
        if callbacks.call_state.is_none() {
            let states = Arc::clone(&call_states);
            callbacks.call_state = Some(observe(move |state| {
                states.lock().unwrap().push(state);
                Box::pin(async {})
            }));
        }
        let handle = TelepathyHandle::new(
            Host::default(),
            &in_process_network_config(0, shared_relay_map()),
            &ScreenshareConfig::default(),
            &Overlay::default(),
            &CodecConfig::new(true, true, 5.0),
            callbacks.handler(),
        );
        Self {
            handle,
            call_states,
        }
    }

    async fn start(&mut self, key: &SecretKey, contacts: &[Contact]) {
        start_ready_manager(&mut self.handle, key, contacts).await;
    }

    async fn wait_for_session(&self, peer: &Contact, label: &str) {
        let deadline = Instant::now() + BOUND;
        while self.handle.session_id(&peer.get_peer_id()).await.is_none() {
            assert!(Instant::now() < deadline, "{label}");
            sleep(Duration::from_millis(20)).await;
        }
    }
}

/// A route to a client that delivers what dialers send and keeps every reply
/// until [Self::open], so handshakes through it reach the client and stall there.
struct StalledRoute {
    address: SocketAddr,
    /// Where the client sees this route's connections come from.
    exit: SocketAddr,
    open: watch::Sender<bool>,
}

impl StalledRoute {
    async fn to(target: SocketAddr) -> Self {
        let entrance = UdpSocket::bind((loopback(), 0)).await.unwrap();
        let exit = UdpSocket::bind((loopback(), 0)).await.unwrap();
        exit.connect(target).await.unwrap();
        let address = entrance.local_addr().unwrap();
        let exit_address = exit.local_addr().unwrap();
        let (open, mut opened) = watch::channel(false);
        tokio::spawn(async move {
            let (mut sent, mut replied) = ([0; 2048], [0; 2048]);
            let mut dialer = None;
            let mut held = Vec::new();
            loop {
                tokio::select! {
                    Ok((length, from)) = entrance.recv_from(&mut sent) => {
                        dialer = Some(from);
                        let _ = exit.send(&sent[..length]).await;
                    }
                    Ok(length) = exit.recv(&mut replied) => held.push(replied[..length].to_vec()),
                    changed = opened.changed() => if changed.is_err() {
                        return;
                    },
                }
                if let Some(dialer) = dialer
                    && *opened.borrow()
                {
                    for reply in held.drain(..) {
                        let _ = entrance.send_to(&reply, dialer).await;
                    }
                }
            }
        });
        Self {
            address,
            exit: exit_address,
            open,
        }
    }

    fn target(&self, key: &SecretKey) -> EndpointAddr {
        EndpointAddr::new(key.public()).with_ip_addr(self.address)
    }

    fn open(&self) {
        self.open.send_replace(true);
    }

    /// How many connections the client has taken from the transport on this route.
    fn taken(&self) -> usize {
        log_lines_containing(&["incoming_connection", &self.exit.to_string()]).len()
    }

    /// How many handshakes through this route the client holds now. The route never
    /// lets one finish, so each ends by timing out or failing, which frees its place.
    /// Only this route's handshakes stall in these tests.
    fn in_handshake(&self) -> usize {
        let ended = log_lines_containing(&["incoming_handshake_timed_out"]).len()
            + log_lines_containing(&["incoming_connection_failed"]).len();
        self.taken() - ended
    }

    async fn wait_taken(&self, count: usize) {
        let deadline = Instant::now() + BOUND;
        while self.taken() < count {
            assert!(
                Instant::now() < deadline,
                "the client took {} of {count} connections",
                self.taken()
            );
            sleep(Duration::from_millis(20)).await;
        }
    }
}

fn identity(nickname: &str) -> (SecretKey, Contact) {
    let key = SecretKey::generate();
    let contact = Contact::new(nickname.to_owned(), key.public().to_string()).unwrap();
    (key, contact)
}

/// The loopback address of the client that runs as `key`. The operating system
/// picks its port whenever its manager starts.
fn address_of(key: &SecretKey) -> SocketAddr {
    let registered = shared_address_lookup()
        .get_endpoint_info(key.public())
        .expect("the client registers its addresses when it starts");
    let port = registered
        .ip_addrs()
        .next()
        .expect("a direct address")
        .port();
    (loopback(), port).into()
}

fn target(key: &SecretKey) -> EndpointAddr {
    EndpointAddr::new(key.public()).with_ip_addr(address_of(key))
}

/// An endpoint with direct loopback connectivity only.
async fn bind_dialer(key: SecretKey) -> Endpoint {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768];
    Endpoint::builder(presets::Empty)
        .secret_key(key)
        .crypto_provider(Arc::new(provider))
        .relay_mode(RelayMode::Disabled)
        .clear_ip_transports()
        .bind_addr((loopback(), 0))
        .unwrap()
        .bind()
        .await
        .unwrap()
}

/// Dials and expects to be turned away once the client knows who is calling.
async fn assert_refused(dialer: &Endpoint, target: EndpointAddr, label: &str) {
    let connection = timeout(BOUND, dialer.connect(target, SESSION_ALPN))
        .await
        .expect("the handshake completes")
        .expect("the transport accepts the connection");
    let closed = timeout(BOUND, connection.closed()).await;
    let Ok(ConnectionError::ApplicationClosed(close)) = &closed else {
        panic!("{label}: expected a refusal, got {closed:?}");
    };
    assert_eq!(close.error_code.into_inner(), 1, "{label}");
    assert_eq!(close.reason.as_ref(), b"unknown peer", "{label}");
    // Count the actual QUIC ADD_ADDRESS frames on the receiving side. Iroh's
    // remote_info can omit candidates even when the peer received them.
    assert_eq!(connection.stats().frame_rx.add_address, 0, "{label}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_caller_gets_direct_addresses_only_after_becoming_a_contact() {
    let (key, _) = identity("Alice Nakamura");
    let (bob_key, bob) = identity("Bob Okafor");
    let mut client = Client::new(RecordingEvents::default());
    client.start(&key, &[]).await;

    // No shared address lookup. Bob knows only the Peer ID and relay.
    let dialer = Endpoint::builder(presets::Empty)
        .secret_key(bob_key)
        .crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .relay_mode(RelayMode::Custom(shared_relay_map().clone()))
        .ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify())
        .clear_ip_transports()
        .bind_addr((loopback(), 0))
        .unwrap()
        .bind()
        .await
        .unwrap();
    timeout(BOUND, dialer.online()).await.unwrap();
    let relay = dialer.addr().relay_urls().next().unwrap().clone();
    let remote = EndpointAddr::new(key.public()).with_relay_url(relay);
    assert_refused(&dialer, remote.clone(), "a stranger over a relay").await;
    assert_refused(&dialer, remote.clone(), "the same stranger reconnecting").await;

    client.handle.update_contact(&bob);
    let (connection, _send, _recv) = open_scripted_session(&dialer, remote).await;
    client
        .wait_for_session(&bob, "the new contact was refused")
        .await;
    timeout(
        BOUND,
        connection.paths_stream().wait_any(|path| path.is_ip()),
    )
    .await
    .expect("the relayed connection gains a direct path")
    .expect("the connection stays open");
    assert!(connection.stats().frame_rx.add_address > 0);
    client.handle.shutdown().await;
    dialer.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn damaged_initial_packets_open_no_session_and_produce_one_diagnostic() {
    let (key, _) = identity("Alice Nakamura");
    let (bob_key, bob) = identity("Bob Okafor");
    let prompts = EventLog::default();
    let mut client = Client::new(RecordingEvents {
        incoming_call: Some(observe({
            let prompts = prompts.clone();
            move |_| {
                prompts.record(());
                Box::pin(async {})
            }
        })),
        ..Default::default()
    });
    client.start(&key, &[]).await;

    let dialer = bind_dialer(bob_key).await;
    let route = UdpSocket::bind((loopback(), 0)).await.unwrap();
    let address = route.local_addr().unwrap();
    let target = EndpointAddr::new(key.public()).with_ip_addr(address);
    let mut packet = [0; 2048];
    let length = tokio::select! {
        received = timeout(BOUND, route.recv(&mut packet)) => received.unwrap().unwrap(),
        _ = dialer.connect(target, SESSION_ALPN) => panic!("the route holds the first packet"),
    };
    // Simulate damage in transit while keeping the datagram recognizable as QUIC.
    packet[length - 1] ^= 1;
    let to_client = address_of(&key);
    route.send_to(&packet[..length], to_client).await.unwrap();
    wait_for_log_line(&["incoming_packet_rejected"], "first damaged packet").await;
    route.send_to(&packet[..length], to_client).await.unwrap();

    // A clean dial can still get as far as the contact check.
    assert_refused(
        &dialer,
        EndpointAddr::new(key.public()).with_ip_addr(to_client),
        "Bob",
    )
    .await;
    assert!(client.handle.session_id(&bob.get_peer_id()).await.is_none());
    client.handle.shutdown().await;
    dialer.close().await;

    let logged = log_lines_containing(&["incoming_packet_rejected"]);
    assert_eq!(logged.len(), 1);
    assert!(logged[0].contains("INFO"));
    assert!(!logged[0].contains(&address.to_string()));
    assert!(log_lines_containing(&["incoming_connection", &address.to_string()]).is_empty());
    assert!(log_lines_containing(&["accept_incoming_failed"]).is_empty());
    assert_eq!(
        log_lines_containing(&["incoming_packets_rejected", "count=2"]).len(),
        1
    );
    assert_eq!(prompts.len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contact_that_dials_before_the_endpoint_is_up_is_admitted() {
    let (key, _) = identity("Alice Nakamura");
    let (bob_key, bob) = identity("Bób Ødegård");
    let client = Client::new(RecordingEvents::default());
    let dialer = bind_dialer(bob_key).await;

    // Keep the advertised address bound while the manager chooses its own port.
    let route = UdpSocket::bind((loopback(), 0)).await.unwrap();
    let target = EndpointAddr::new(key.public()).with_ip_addr(route.local_addr().unwrap());
    let mut dial = std::pin::pin!(open_scripted_session(&dialer, target));
    let mut packet = [0; 2048];
    let (length, from_dialer) = timeout(BOUND, async {
        tokio::select! {
            packet = route.recv_from(&mut packet) => packet.expect("receive Bob's first packet"),
            _ = &mut dial => panic!("the dial must wait for Alice's endpoint"),
        }
    })
    .await
    .expect("Bob starts the dial before Alice starts her manager");

    // As the app starts, the contacts arrive with the identity.
    client
        .handle
        .set_identity(&key.to_bytes(), vec![bob.clone()], Vec::new())
        .await
        .unwrap();
    client.handle.start_manager_and_wait().await.unwrap();
    let to_client = address_of(&key);
    route.send_to(&packet[..length], to_client).await.unwrap();

    tokio::select! {
        _ = async {
            loop {
                let (length, from) = route.recv_from(&mut packet).await.unwrap();
                let to = if from == from_dialer { to_client } else { from_dialer };
                route.send_to(&packet[..length], to).await.unwrap();
            }
        } => unreachable!("the route forwards until shutdown"),
        _ = async {
            let session = dial.await;
            client.wait_for_session(&bob, "the contact was refused").await;
            assert_eq!(session.0.close_reason(), None);
            client.handle.shutdown().await;
            dialer.close().await;
        } => {},
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_renamed_contacts_next_call_message_uses_the_new_name() {
    let (key, _) = identity("Alice Nakamura");
    let (bob_key, bob) = identity("Bob");
    let mut client = Client::new(RecordingEvents::default());
    client.start(&key, std::slice::from_ref(&bob)).await;
    let endpoint = bind_scripted_peer(shared_relay_map(), bob_key).await;
    let (_connection, mut send, mut recv) = open_scripted_session(&endpoint, key.public()).await;
    client.wait_for_session(&bob, "bob was refused").await;
    let session = client.handle.session_id(&bob.get_peer_id()).await;

    let mut renamed = bob.clone();
    renamed.set_nickname("Bób Ødegård 🎻".to_owned());
    client.handle.update_contact(&renamed);
    client.handle.start_call(&renamed).await.unwrap();
    let ScriptedControl::Hello { offer_id, .. } = read_scripted_control(&mut recv).await else {
        panic!("the call starts with an offer");
    };
    let reason = ScriptedRejectReason::Declined;
    send_scripted_control(&mut send, ScriptedControl::Reject { offer_id, reason }).await;

    timeout(
        BOUND,
        wait_for_call_ended_contains(
            &client.call_states,
            "Bób Ødegård 🎻 did not accept the call",
            true,
            "alice",
        ),
    )
    .await
    .unwrap_or_else(|_| panic!("got {:?}", call_state_snapshot(&client.call_states)));
    assert_eq!(client.handle.session_id(&bob.get_peer_id()).await, session);
    client.handle.shutdown().await;
    endpoint.close().await;
}

/// A start can fail, here because the manager is not running yet. The contact
/// was saved all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_whose_session_start_failed_is_admitted_when_it_dials() {
    let (key, _) = identity("Alice Nakamura");
    let (bob_key, bob) = identity("Bob Okafor");
    let client = Client::new(RecordingEvents::default());
    client
        .handle
        .set_identity(&key.to_bytes(), Vec::new(), Vec::new())
        .await
        .unwrap();
    client.handle.update_contact(&bob);
    client
        .handle
        .try_start_session(&bob)
        .await
        .expect_err("precondition: no manager runs the start");
    client.handle.start_manager_and_wait().await.unwrap();

    let dialer = bind_dialer(bob_key).await;
    let _session = open_scripted_session(&dialer, target(&key)).await;
    client
        .wait_for_session(&bob, "the contact was refused")
        .await;
    client.handle.shutdown().await;
    dialer.close().await;
}

/// The frontend answers nothing after the manager started.
#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_frontend_neither_holds_strangers_nor_keeps_contacts_out() {
    let (key, _) = identity("Alice Nakamura");
    let (bob_key, bob) = identity("Bob Okafor");
    let callbacks = RecordingEvents {
        session_status: Some(observe(|_| Box::pin(pending()))),
        call_state: Some(observe(|_| Box::pin(pending()))),
        video_lifecycle: Some(observe(|_| Box::pin(pending()))),
        message_received: Some(observe(|_| Box::pin(pending()))),
        statistics: Some(observe(|_| Box::pin(pending()))),
        ..Default::default()
    };
    let mut client = Client::new(callbacks);
    client.start(&key, std::slice::from_ref(&bob)).await;

    let stranger = bind_dialer(SecretKey::generate()).await;
    assert_refused(&stranger, target(&key), "a stranger").await;
    let dialer = bind_dialer(bob_key).await;
    let _session = open_scripted_session(&dialer, target(&key)).await;
    client
        .wait_for_session(&bob, "the contact was refused")
        .await;

    client.handle.shutdown().await;
    dialer.close().await;
}

/// Strangers hold every handshake the client allows and more are waiting, before
/// and after the contact. Its turn comes as their time runs out.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_gets_in_while_strangers_stall_their_handshakes() {
    let (key, _) = identity("Alice Nakamura");
    let (bob_key, bob) = identity("Bob Okafor");
    let mut client = Client::new(RecordingEvents::default());
    client.start(&key, std::slice::from_ref(&bob)).await;
    let route = StalledRoute::to(address_of(&key)).await;
    let stranger = bind_dialer(SecretKey::generate()).await;
    let stalled = route.target(&key);
    let stall = |count: usize| {
        for _ in 0..count {
            let (stranger, stalled) = (stranger.clone(), stalled.clone());
            tokio::spawn(async move { stranger.connect(stalled, SESSION_ALPN).await });
        }
    };

    stall(MAX_INCOMING_HANDSHAKES + 16);
    route.wait_taken(MAX_INCOMING_HANDSHAKES).await;
    let dialer = bind_dialer(bob_key).await;
    let session = tokio::spawn({
        let (dialer, target) = (dialer.clone(), target(&key));
        async move { open_scripted_session(&dialer, target).await }
    });
    sleep(Duration::from_secs(1)).await;
    // A slow machine can reach this after the first handshakes timed out and others
    // took their places, so the client's count of open handshakes is what is limited.
    let in_handshake = route.in_handshake();
    assert!(
        in_handshake <= MAX_INCOMING_HANDSHAKES,
        "the client took on more handshakes than it allows: {in_handshake}"
    );
    stall(MAX_INCOMING_HANDSHAKES);

    let session = session.await.expect("the contact's dial");
    client
        .wait_for_session(&bob, "the contact was refused")
        .await;
    assert_eq!(session.0.close_reason(), None);
    client.handle.shutdown().await;
    dialer.close().await;
    stranger.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contact_removed_during_its_handshake_is_refused() {
    let (key, _) = identity("Alice Nakamura");
    let (bob_key, bob) = identity("Bob Okafor");
    let mut client = Client::new(RecordingEvents::default());
    client.start(&key, std::slice::from_ref(&bob)).await;
    let route = StalledRoute::to(address_of(&key)).await;
    let dialer = bind_dialer(bob_key).await;
    let refused = tokio::spawn({
        let (dialer, target) = (dialer.clone(), route.target(&key));
        async move { assert_refused(&dialer, target, "the removed contact").await }
    });
    route.wait_taken(1).await;

    client.handle.stop_session(&bob).await;
    route.open();

    refused.await.expect("the removed contact's dial");
    client.handle.shutdown().await;
    dialer.close().await;
}

/// A switch to another profile is prepared and not committed. A contact of that
/// profile must not learn, by being let in, that the two profiles belong together.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_of_the_next_profile_is_refused_until_the_switch_commits() {
    let (work_key, _) = identity("Work");
    let (home_key, _) = identity("Home");
    let (colleague_key, colleague) = identity("Ngozi Adébáyò");
    let (sister_key, sister) = identity("Mei Tanaka");
    let mut client = Client::new(RecordingEvents::default());
    client
        .start(&work_key, std::slice::from_ref(&colleague))
        .await;
    let sister_dialer = bind_dialer(sister_key).await;
    let colleague_dialer = bind_dialer(colleague_key).await;

    let switch = client
        .handle
        .prepare_identity_switch(home_key.to_bytes(), vec![sister.clone()], Vec::new())
        .await
        .expect("prepare the switch");
    let work = target(&work_key);
    assert_refused(&sister_dialer, work, "a contact of the next profile").await;

    switch.commit().await.expect("commit the switch");
    let _session = open_scripted_session(&sister_dialer, target(&home_key)).await;
    client
        .wait_for_session(&sister, "refused after the switch")
        .await;
    let home = target(&home_key);
    assert_refused(&colleague_dialer, home, "a contact of the previous profile").await;

    client.handle.shutdown().await;
    sister_dialer.close().await;
    colleague_dialer.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blocked_peer_is_refused_as_a_stranger_until_it_is_unblocked() {
    let (key, alice) = identity("Alice Nakamura");
    let (bob_key, bob) = identity("Bób Ødegård");
    let mut client = Client::new(RecordingEvents::default());
    client.start(&key, std::slice::from_ref(&bob)).await;
    let dialer = bind_dialer(bob_key).await;
    let (connection, _send, _recv) = open_scripted_session(&dialer, target(&key)).await;
    client.wait_for_session(&bob, "bob was refused").await;

    client.handle.block_peer(bob.get_peer_id()).await;
    timeout(BOUND, connection.closed())
        .await
        .expect("the block closes the open connection");
    assert_refused(&dialer, target(&key), "a blocked contact").await;

    // The frontend can still hold the contact, or a room that lists the peer.
    client.handle.update_contact(&bob);
    assert_refused(&dialer, target(&key), "a blocked peer saved as a contact").await;
    let start = client.handle.try_start_session(&bob).await;
    let join = client
        .handle
        .join_room(vec![alice.peer_id(), bob.peer_id()])
        .await;
    for refused in [
        start.expect_err("dialed a blocked peer").to_string(),
        join.expect_err("joined a blocked peer's room").to_string(),
    ] {
        assert!(
            refused.contains(&bob.peer_id()),
            "names the peer: {refused}"
        );
    }
    let slot = client.handle.call_slot().current();
    assert_eq!(slot, CallSlotState::Idle, "the refused join frees the slot");

    client.handle.unblock_peer(bob.get_peer_id());
    assert_refused(&dialer, target(&key), "an unblocked peer nobody added").await;
    client.handle.update_contact(&bob);
    let _session = open_scripted_session(&dialer, target(&key)).await;
    client
        .wait_for_session(&bob, "refused after it was unblocked and added")
        .await;
    client.handle.shutdown().await;
    dialer.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contact_blocked_during_its_handshake_is_refused() {
    let (key, _) = identity("Alice Nakamura");
    let (bob_key, bob) = identity("Bob Okafor");
    let mut client = Client::new(RecordingEvents::default());
    client.start(&key, std::slice::from_ref(&bob)).await;
    let route = StalledRoute::to(address_of(&key)).await;
    let dialer = bind_dialer(bob_key).await;
    let refused = tokio::spawn({
        let (dialer, target) = (dialer.clone(), route.target(&key));
        async move { assert_refused(&dialer, target, "the blocked contact").await }
    });
    route.wait_taken(1).await;

    client.handle.block_peer(bob.get_peer_id()).await;
    route.open();

    refused.await.expect("the blocked contact's dial");
    client.handle.shutdown().await;
    dialer.close().await;
}

/// The stored contacts can still have the peer when saving them failed after a block.
#[tokio::test(flavor = "multi_thread")]
async fn each_identity_brings_its_own_block_list() {
    let (work_key, _) = identity("Work");
    let (home_key, _) = identity("Home");
    let (bob_key, bob) = identity("Bob Okafor");
    let client = Client::new(RecordingEvents::default());
    client
        .handle
        .set_identity(
            &work_key.to_bytes(),
            vec![bob.clone()],
            vec![bob.get_peer_id()],
        )
        .await
        .unwrap();
    client.handle.start_manager_and_wait().await.unwrap();
    // Each start adds its address to the lookup, which would keep the closed ones first.
    let forget_address = || shared_address_lookup().remove_endpoint_info(work_key.public());
    let dialer = bind_dialer(bob_key).await;
    assert_refused(&dialer, target(&work_key), "blocked from the start").await;
    forget_address();
    client.handle.restart_manager().await.unwrap();
    assert_refused(&dialer, target(&work_key), "blocked after a restart").await;

    let switch = client
        .handle
        .prepare_identity_switch(home_key.to_bytes(), Vec::new(), Vec::new())
        .await
        .unwrap();
    switch.commit().await.unwrap();
    client.handle.update_contact(&bob);
    let _session = open_scripted_session(&dialer, target(&home_key)).await;
    client
        .wait_for_session(&bob, "refused by a profile that did not block it")
        .await;

    let switch = client
        .handle
        .prepare_identity_switch(
            work_key.to_bytes(),
            vec![bob.clone()],
            vec![bob.get_peer_id()],
        )
        .await
        .unwrap();
    forget_address();
    switch.commit().await.unwrap();
    assert_refused(&dialer, target(&work_key), "blocked after switching back").await;
    client.handle.shutdown().await;
    dialer.close().await;
}
