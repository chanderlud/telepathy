//! A contact that stops reading its control stream keeps nothing of ours waiting.
//! Hang-ups, session teardown and shutdown finish without it, and the last message
//! of a session still reaches a peer that does read.
//!
//! The contact is scripted. It gives the control stream a receive window of a few
//! bytes, so a real session's write stalls until the test reads.

use crate::common::{
    ClientHarness, DEFAULT_SAMPLE_RATE, PromptAnswers, RecordingEvents, RecordingTelepathyHandle,
    build_client, call_state_snapshot, in_process_network_config, init_test_tracing, observe,
    shared_relay_map, start_ready_manager, wait_for_connected, wait_for_log_line,
    wait_for_room_join_count,
};
use crate::scripted_peer::{
    SESSION_ALPN, ScriptedControl, ScriptedRecv, ScriptedRejectReason, ScriptedSend,
    bind_scripted_peer, open_scripted_session_with_window, open_scripted_stream,
    read_scripted_control, send_scripted_control,
};
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::Connection;
use iroh::{Endpoint, PublicKey, SecretKey};
use speedy::Writable;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{
    CallState, CodecConfig, Contact, ManagerState, ScreenshareConfig, SessionStatus,
};
use tokio::time::{Instant, sleep, timeout, timeout_at};
use tokio_util::bytes::Bytes;

/// Smaller than any control frame, even after [read_frame_start], so every write
/// waits for the peer to read.
const STALLING_WINDOW: u32 = 4;

/// Holds every small control message these tests exchange.
const OPEN_WINDOW: u32 = 64 * 1024;

/// How long the caller waits for an answer (`HELLO_TIMEOUT` and `OFFER_ANSWER_MARGIN`
/// in `internal.rs`), and a little more.
const PAST_THE_OFFER_WINDOW: Duration = Duration::from_millis(12_500);

/// Bound on anything the client does without waiting for the peer.
const PROMPTLY: Duration = Duration::from_secs(5);

const OFFER: u64 = 0x7d1c_90ab_4e26_b358;

/// `GoodbyeReason::None`, the reason of a plain hang-up.
const HUNG_UP: u32 = 3;

/// A video offer from a newer version, which the client answers with a rejection.
#[derive(Writable)]
struct NewerVideoEnvelope {
    session_id: [u8; 16],
    revision: u8,
    opens_session: bool,
    body: Vec<u8>,
}

#[derive(Writable)]
enum NewerControl {
    #[speedy(tag = 7)]
    Video { envelope: NewerVideoEnvelope },
}

/// A real client and a scripted contact that has dialed it.
struct ScriptedContact {
    client: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    client_id: PublicKey,
    contact: Contact,
    states: Arc<Mutex<Vec<CallState>>>,
    endpoint: Endpoint,
    connection: Connection,
    send: ScriptedSend,
    recv: ScriptedRecv,
}

impl ScriptedContact {
    /// Dials the client with a control stream that holds `window` unread bytes.
    async fn dial(window: u32) -> Self {
        init_test_tracing();
        // The client sorts first, so it defers a second connection from the contact
        // while the first is live.
        let (client_key, contact_key) = loop {
            let keys = (SecretKey::generate(), SecretKey::generate());
            if keys.0.public() < keys.1.public() {
                break keys;
            }
        };
        let client_id = client_key.public();
        let contact =
            Contact::new("Nadia Okonkwo".into(), contact_key.public().to_string()).unwrap();
        let states = Arc::new(Mutex::new(Vec::new()));
        let client = build_client(
            shared_relay_map(),
            client_key,
            vec![contact.clone()],
            &CodecConfig::new(true, true, 5.0),
            MockAudioHost::new(
                MockAudioInput::default(),
                DEFAULT_SAMPLE_RATE,
                MockAudioOutput,
                DEFAULT_SAMPLE_RATE,
            ),
            states.clone(),
        )
        .await;
        let endpoint = bind_scripted_peer(shared_relay_map(), contact_key).await;
        let (connection, send, recv) =
            open_scripted_session_with_window(&endpoint, client_id, window).await;
        client
            .session_status_probe
            .wait_for(
                contact.get_peer_id().as_bytes(),
                SessionStatus::Connected {
                    relayed: false,
                    remote_address: String::new(),
                },
            )
            .await;
        Self {
            client,
            client_id,
            contact,
            states,
            endpoint,
            connection,
            send,
            recv,
        }
    }

    /// The contact calls and the client answers.
    async fn call(&mut self) {
        send_scripted_control(&mut self.send, ScriptedControl::hello(OFFER)).await;
        assert_eq!(
            read_scripted_control(&mut self.recv).await,
            ScriptedControl::hello_ack(OFFER)
        );
        wait_for_connected(&self.states, "the client answers the contact").await;
    }

    fn slot(&self) -> CallSlotState {
        self.client.telepathy.call_slot().snapshot().state
    }

    async fn shut_down_promptly(&self) {
        timeout(PROMPTLY, self.client.telepathy.shutdown())
            .await
            .expect("shutdown must not wait for the peer to read");
    }
}

/// Reads the start of a frame that does not fit the stream's window. The rest of it
/// stays unwritten, which proves that the client is in the middle of writing it.
async fn read_frame_start(recv: &mut ScriptedRecv) {
    timeout(PROMPTLY, recv.get_mut().read_exact(&mut [0; 4]))
        .await
        .expect("the client writes a frame")
        .expect("read the start of the frame");
}

/// Reads the keep-alive a session starts with, so the next frame is one the test caused.
async fn read_keep_alive(recv: &mut ScriptedRecv) {
    timeout(PROMPTLY, recv.next())
        .await
        .expect("the session starts with a keep-alive")
        .expect("the control stream stays open")
        .expect("read the keep-alive");
}

/// Every video offer from a newer version gets a small rejection. A contact that sends
/// many and reads none of the rejections must not keep the call from ending.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_ends_a_call_whose_peer_stopped_reading() {
    let mut peer = ScriptedContact::dial(1024).await;
    peer.call().await;
    for index in 0..256_u64 {
        let mut session_id = [0; 16];
        session_id[..8].copy_from_slice(&index.to_le_bytes());
        let offer = NewerControl::Video {
            envelope: NewerVideoEnvelope {
                session_id,
                revision: 2,
                opens_session: true,
                body: vec![],
            },
        };
        peer.send
            .send(Bytes::from(offer.write_to_vec().unwrap()))
            .await
            .expect("send a video offer");
    }

    peer.client.telepathy.end_call().await;

    assert_eq!(
        peer.slot(),
        CallSlotState::Idle,
        "the hang-up must release the call slot"
    );
    peer.client
        .telepathy
        .start_call(&peer.contact)
        .await
        .expect("the next call can start");
    peer.shut_down_promptly().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_does_not_wait_for_an_idle_peer_to_read() {
    let mut peer = ScriptedContact::dial(STALLING_WINDOW).await;
    // The session's first keep-alive.
    read_frame_start(&mut peer.recv).await;

    peer.shut_down_promptly().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_does_not_wait_for_a_called_peer_to_read() {
    let mut peer = ScriptedContact::dial(STALLING_WINDOW).await;
    read_keep_alive(&mut peer.recv).await;
    peer.client
        .telepathy
        .start_call(&peer.contact)
        .await
        .unwrap();
    // The call offer.
    read_frame_start(&mut peer.recv).await;

    peer.shut_down_promptly().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_does_not_wait_for_a_room_member_to_read() {
    let mut peer = ScriptedContact::dial(STALLING_WINDOW).await;
    let contact_id = peer.contact.get_peer_id().to_string();
    peer.client
        .telepathy
        .join_room(vec![contact_id.clone()])
        .await
        .unwrap();
    let ScriptedControl::Hello {
        offer_id,
        room_hash: Some(_),
        ..
    } = read_scripted_control(&mut peer.recv).await
    else {
        panic!("the client offers the room to its member");
    };
    send_scripted_control(&mut peer.send, ScriptedControl::hello_ack(offer_id)).await;
    wait_for_room_join_count(&peer.states, &contact_id, 1).await;

    // The goodbye does not fit the window either.
    peer.shut_down_promptly().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_does_not_wait_for_a_deferred_candidate_to_read() {
    let mut peer = ScriptedContact::dial(OPEN_WINDOW).await;
    peer.call().await;
    let (_candidate, mut send, mut recv) =
        open_scripted_session_with_window(&peer.endpoint, peer.client_id, STALLING_WINDOW).await;
    wait_for_log_line(
        &[
            "session_candidate_keepalive_received",
            &peer.contact.get_peer_id().to_string(),
        ],
        "the second connection waits behind the call",
    )
    .await;
    send_scripted_control(&mut send, ScriptedControl::hello(OFFER + 1)).await;
    // The candidate answers that the client is busy.
    read_frame_start(&mut recv).await;

    peer.shut_down_promptly().await;
}

/// The callee's window starts when the offer has arrived, so the caller's must not run
/// while the offer still waits to be sent.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_expires_from_when_it_was_sent() {
    let mut peer = ScriptedContact::dial(STALLING_WINDOW).await;
    read_keep_alive(&mut peer.recv).await;
    peer.client
        .telepathy
        .start_call(&peer.contact)
        .await
        .unwrap();
    sleep(PAST_THE_OFFER_WINDOW).await;
    assert!(
        !call_state_snapshot(&peer.states)
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(..))),
        "an offer that is still being sent must not expire"
    );

    let ScriptedControl::Hello { offer_id, .. } = read_scripted_control(&mut peer.recv).await
    else {
        panic!("the client offers a call");
    };
    send_scripted_control(&mut peer.send, ScriptedControl::hello_ack(offer_id)).await;

    wait_for_connected(&peer.states, "the client's offer is still open").await;
    peer.connection.close(0u32.into(), b"test done");
    peer.shut_down_promptly().await;
}

/// Closing a connection discards what the peer has not received yet, so the session
/// has to see its last message through first.
#[tokio::test(flavor = "multi_thread")]
async fn the_goodbye_of_a_shutdown_reaches_the_peer() {
    // The goodbye needs several round trips through this window.
    let mut peer = ScriptedContact::dial(STALLING_WINDOW).await;
    peer.call().await;

    let (goodbye, shut_down) = tokio::join!(
        read_scripted_control(&mut peer.recv),
        timeout(PROMPTLY, peer.client.telepathy.shutdown())
    );

    assert_eq!(goodbye, ScriptedControl::Goodbye { reason: HUNG_UP });
    shut_down.expect("the client shuts down");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejection_that_ends_the_session_reaches_the_peer() {
    let mut peer = ScriptedContact::dial(STALLING_WINDOW).await;
    let mut offer = ScriptedControl::hello(OFFER);
    if let ScriptedControl::Hello { sample_rate, .. } = &mut offer {
        *sample_rate = 0;
    }
    send_scripted_control(&mut peer.send, offer).await;

    assert_eq!(
        read_scripted_control(&mut peer.recv).await,
        ScriptedControl::Reject {
            offer_id: OFFER,
            reason: ScriptedRejectReason::Declined,
        }
    );
    peer.shut_down_promptly().await;
}

/// A session flushes its last messages after its loop has ended. A call handed to it then
/// would be dropped without a word.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_is_refused_while_the_contacts_only_session_finishes() {
    let mut peer = ScriptedContact::dial(STALLING_WINDOW).await;
    let mut offer = ScriptedControl::hello(OFFER);
    if let ScriptedControl::Hello { sample_rate, .. } = &mut offer {
        *sample_rate = 0;
    }
    // The client refuses this offer and ends the session. The refusal does not fit the
    // window, so the session keeps waiting for it to arrive.
    send_scripted_control(&mut peer.send, offer).await;
    wait_for_log_line(
        &[
            "invalid_audio_header_rejected",
            &peer.contact.get_peer_id().to_string(),
        ],
        "the client ends the session",
    )
    .await;
    assert!(
        peer.client
            .telepathy
            .session_id(&peer.contact.get_peer_id())
            .await
            .is_some(),
        "precondition: the session has not finished its last write"
    );

    let started = timeout(PROMPTLY, peer.client.telepathy.start_call(&peer.contact))
        .await
        .expect("the start is answered");

    assert!(started.is_err(), "no session can place this call");
    assert_eq!(peer.slot(), CallSlotState::Idle);
    peer.shut_down_promptly().await;
}

/// The first session sent the whole offer. The second one never gets it onto the wire,
/// which must not give the caller more time.
#[tokio::test(flavor = "multi_thread")]
async fn a_redriven_offer_that_is_never_sent_expires_with_the_first_one() {
    let mut peer = ScriptedContact::dial(OPEN_WINDOW).await;
    peer.client
        .telepathy
        .start_call(&peer.contact)
        .await
        .unwrap();
    assert!(matches!(
        read_scripted_control(&mut peer.recv).await,
        ScriptedControl::Hello { .. }
    ));
    let offered_at = Instant::now();
    let (_candidate, _send, mut recv) =
        open_scripted_session_with_window(&peer.endpoint, peer.client_id, STALLING_WINDOW).await;
    wait_for_log_line(
        &[
            "session_candidate_keepalive_received",
            &peer.contact.get_peer_id().to_string(),
        ],
        "the second connection waits behind the first",
    )
    .await;
    peer.connection.close(0u32.into(), b"replaced");
    // The offer again.
    read_frame_start(&mut recv).await;

    let ended = async {
        while !call_state_snapshot(&peer.states)
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(..)))
        {
            sleep(Duration::from_millis(25)).await;
        }
    };
    timeout_at(
        offered_at + PAST_THE_OFFER_WINDOW + Duration::from_secs(2),
        ended,
    )
    .await
    .expect("the offer expires at its first deadline");
    assert!(
        offered_at.elapsed() > PAST_THE_OFFER_WINDOW - Duration::from_secs(1),
        "the re-drive keeps the whole window of the first offer"
    );
    assert_eq!(peer.slot(), CallSlotState::Idle);
    peer.shut_down_promptly().await;
}

/// A contact can connect and never open the control stream a session starts with. Returns
/// the contact and such a connection, which the client has made the contact's session.
async fn silent_session() -> (ScriptedContact, Connection) {
    let contact = ScriptedContact::dial(OPEN_WINDOW).await;
    let peer = contact.contact.get_peer_id();
    let first_session = contact.client.telepathy.session_id(&peer).await;
    contact.connection.close(0u32.into(), b"reconnecting");
    let silent = contact
        .endpoint
        .connect(contact.client_id, SESSION_ALPN)
        .await
        .unwrap();
    timeout(PROMPTLY, async {
        loop {
            let session = contact.client.telepathy.session_id(&peer).await;
            if session.is_some() && session != first_session {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the silent connection becomes the contact's session");
    (contact, silent)
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_does_not_wait_for_a_contact_to_open_its_stream() {
    let (contact, silent) = silent_session().await;

    let stopped = timeout(PROMPTLY, contact.client.telepathy.shutdown()).await;

    silent.close(0u32.into(), b"test done");
    contact.endpoint.close().await;
    assert!(
        stopped.is_ok(),
        "shutdown waited for a stream the contact never opened"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_does_not_wait_for_a_contact_to_open_its_stream() {
    let (peer, silent) = silent_session().await;
    let telepathy = &peer.client.telepathy;
    telepathy.start_call(&peer.contact).await.unwrap();
    assert_eq!(peer.slot(), CallSlotState::PendingOutgoing);

    let hung_up = timeout(Duration::from_secs(2), telepathy.end_call()).await;

    assert!(hung_up.is_ok(), "end_call waited for the contact");
    assert_eq!(peer.slot(), CallSlotState::Idle);
    // The next call belongs to the user again, and is the only one the contact gets.
    telepathy.start_call(&peer.contact).await.unwrap();
    let next = telepathy.call_slot().snapshot();
    let (mut send, mut recv) = open_scripted_stream(&silent, ScriptedControl::KeepAlive).await;
    let ScriptedControl::Hello { offer_id, .. } = read_scripted_control(&mut recv).await else {
        panic!("the client offers the second call");
    };
    assert_eq!(telepathy.call_slot().snapshot(), next);
    send_scripted_control(&mut send, ScriptedControl::hello_ack(offer_id)).await;
    wait_for_connected(&peer.states, "the second call").await;
    assert!(
        !call_state_snapshot(&peer.states)
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(..))),
        "the user ended the first call and needs no notice"
    );
    peer.shut_down_promptly().await;
}

/// Nothing else ends this call, because the contact has not been sent the offer.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_ends_once_when_the_contact_never_opens_its_stream() {
    let (peer, silent) = silent_session().await;
    peer.client
        .telepathy
        .start_call(&peer.contact)
        .await
        .unwrap();

    let ended = timeout(PAST_THE_OFFER_WINDOW + PROMPTLY, async {
        silent.closed().await;
        while peer.slot() != CallSlotState::Idle {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await;

    assert!(ended.is_ok(), "the call rings on: {:?}", peer.slot());
    let states = Arc::clone(&peer.states);
    // The shutdown delivers what the frontend has not heard yet.
    peer.shut_down_promptly().await;
    let states = call_state_snapshot(&states);
    assert!(
        matches!(&states[..], [CallState::CallEnded(..)]),
        "the user hears one end: {states:?}"
    );
}

/// A contact can also open that connection beside a live session and close the session
/// while it is called, which leaves the call to the silent connection.
async fn call_left_to_a_silent_connection() -> (ScriptedContact, Connection) {
    let mut peer = ScriptedContact::dial(OPEN_WINDOW).await;
    let silent = peer
        .endpoint
        .connect(peer.client_id, SESSION_ALPN)
        .await
        .unwrap();
    wait_for_log_line(
        &[
            "session_collision_deferred_candidate",
            &peer.contact.get_peer_id().to_string(),
        ],
        "the silent connection waits behind the session",
    )
    .await;
    peer.client
        .telepathy
        .start_call(&peer.contact)
        .await
        .unwrap();
    assert!(matches!(
        read_scripted_control(&mut peer.recv).await,
        ScriptedControl::Hello { .. }
    ));
    peer.connection.close(0u32.into(), b"reconnecting");
    (peer, silent)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_left_to_a_silent_connection_ends_once() {
    let (peer, silent) = call_left_to_a_silent_connection().await;

    let ended = timeout(PAST_THE_OFFER_WINDOW + PROMPTLY, async {
        silent.closed().await;
        while peer.slot() != CallSlotState::Idle {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await;

    assert!(ended.is_ok(), "the call rings on: {:?}", peer.slot());
    let states = Arc::clone(&peer.states);
    // The shutdown delivers what the frontend has not heard yet.
    peer.shut_down_promptly().await;
    let states = call_state_snapshot(&states);
    assert!(
        matches!(&states[..], [CallState::CallEnded(..)]),
        "the user hears one end: {states:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_ends_a_call_left_to_a_silent_connection() {
    let (peer, _silent) = call_left_to_a_silent_connection().await;
    wait_for_log_line(
        &[
            "session_collision_candidate_promoted",
            &peer.contact.get_peer_id().to_string(),
        ],
        "the silent connection takes over the call",
    )
    .await;

    let hung_up = timeout(Duration::from_secs(2), peer.client.telepathy.end_call()).await;

    assert!(hung_up.is_ok(), "end_call waited for the contact");
    assert_eq!(peer.slot(), CallSlotState::Idle);
    peer.shut_down_promptly().await;
}

/// Every manager state and session status in the order the frontend is told.
#[derive(Clone, Default)]
struct Timeline(Arc<Mutex<Vec<(Instant, String)>>>);

impl Timeline {
    fn record(&self, event: String) {
        self.0.lock().unwrap().push((Instant::now(), event));
    }

    fn snapshot(&self) -> Vec<(Instant, String)> {
        self.0.lock().unwrap().clone()
    }

    fn callbacks(&self) -> RecordingEvents {
        let (statuses, managers) = (self.clone(), self.clone());
        RecordingEvents {
            session_status: Some(observe(move |(status, _): (SessionStatus, PublicKey)| {
                statuses.record(format!("session {status:?}"));
                Box::pin(async {})
            })),
            manager_state: Some(observe(move |state: ManagerState| {
                managers.record(format!("manager {state:?}"));
                Box::pin(async {})
            })),
            call_state: None,
            call_events: Default::default(),
            video_lifecycle: None,
            message_received: None,
            prompts: PromptAnswers::default(),
            fail_prompts: false,
            incoming_call: None,
            incoming_call_closed: None,
            statistics: None,
            exact_lifecycle: None,
        }
    }

    /// The Connected statuses told after `marker` and before the next manager state,
    /// with how long after the marker each came.
    fn connected_after(&self, marker: &str) -> Vec<Duration> {
        let events = self.snapshot();
        let mut found = Vec::new();
        for (index, (marked_at, _)) in events
            .iter()
            .enumerate()
            .filter(|(_, (_, event))| event == marker)
        {
            found.extend(
                events[index + 1..]
                    .iter()
                    .take_while(|(_, event)| !event.starts_with("manager"))
                    .filter(|(_, event)| event.starts_with("session Connected"))
                    .map(|(at, _)| *at - *marked_at),
            );
        }
        found
    }
}

type TimelineClient = RecordingTelepathyHandle<MockAudioHost<MockAudioInput, MockAudioOutput>>;

async fn timeline_client(
    timeline: &Timeline,
    key: SecretKey,
    contacts: Vec<Contact>,
) -> TimelineClient {
    let mut client: TimelineClient = TelepathyHandle::new(
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        &in_process_network_config(0, shared_relay_map()),
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &CodecConfig::new(true, true, 5.0),
        timeline.callbacks().handler(),
    );
    start_ready_manager(&mut client, &key, &contacts).await;
    client
}

/// A contact whose first connection never opened its stream, so that session ended by
/// itself and the contact's second connection took over.
struct TakenOver {
    timeline: Timeline,
    client: TimelineClient,
    contact: Contact,
    endpoint: Endpoint,
    /// Held open, because dropping it would close it.
    _abandoned: Connection,
    current: (Connection, ScriptedSend, ScriptedRecv),
}

impl TakenOver {
    async fn new(window: u32) -> Self {
        init_test_tracing();
        let (client_key, contact_key) = loop {
            let keys = (SecretKey::generate(), SecretKey::generate());
            if keys.0.public() < keys.1.public() {
                break keys;
            }
        };
        let client_id = client_key.public();
        let contact =
            Contact::new("Nadia Okonkwo".into(), contact_key.public().to_string()).unwrap();
        let peer = contact.get_peer_id();
        let timeline = Timeline::default();
        let client = timeline_client(&timeline, client_key, vec![contact.clone()]).await;
        let endpoint = bind_scripted_peer(shared_relay_map(), contact_key).await;
        let abandoned = endpoint.connect(client_id, SESSION_ALPN).await.unwrap();
        timeout(PROMPTLY, async {
            while client.session_id(&peer).await.is_none() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the silent connection becomes the session");
        let current = open_scripted_session_with_window(&endpoint, client_id, window).await;
        for event in [
            "session_stream_never_opened",
            "session_collision_candidate_promoted",
        ] {
            wait_for_log_line(
                &[event, &peer.to_string()],
                "the second connection takes over",
            )
            .await;
        }
        Self {
            timeline,
            client,
            contact,
            endpoint,
            _abandoned: abandoned,
            current,
        }
    }
}

/// SESS-06: once a contact's last session has ended, the contact stays offline.
#[tokio::test(flavor = "multi_thread")]
async fn sess_06_a_contact_without_a_session_stays_offline() {
    let peer = TakenOver::new(OPEN_WINDOW).await;
    peer.current.0.close(0u32.into(), b"contact went offline");
    let id = peer.contact.get_peer_id();
    timeout(PROMPTLY, async {
        while peer.client.session_id(&id).await.is_some() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the contact's last session ends");
    sleep(Duration::from_millis(3_500)).await;

    let late = peer.timeline.connected_after("session Inactive");
    let has_session = peer.client.session_id(&id).await.is_some();
    peer.client.shutdown().await;
    peer.endpoint.close().await;
    assert!(!has_session, "precondition: the contact has no session");
    assert!(
        late.is_empty(),
        "the contact is shown online without a session, {late:?} after Inactive"
    );
}

/// SESS-06: no session status follows Stopped. The current session waits its one second
/// for the contact to read an offer, as it does behind any stalled network.
#[tokio::test(flavor = "multi_thread")]
async fn sess_06_no_status_follows_stopped_after_a_takeover() {
    let peer = TakenOver::new(STALLING_WINDOW).await;
    peer.client.start_call(&peer.contact).await.unwrap();
    sleep(Duration::from_millis(200)).await;

    peer.client.shutdown().await;

    let late = peer.timeline.connected_after("manager Stopped");
    drop(peer.current);
    peer.endpoint.close().await;
    assert!(
        late.is_empty(),
        "a session reported Connected {late:?} after the manager stopped"
    );
}
