//! Sessions with a contact that is slow to read its control stream.
//!
//! The contact is scripted. It gives the control stream a receive window of a few
//! bytes, so a real session's write stalls until the test reads.

use crate::common::{
    ClientHarness, DEFAULT_SAMPLE_RATE, build_client, call_state_snapshot, init_test_tracing,
    shared_relay_map, wait_for_connected,
};
use crate::scripted_peer::{
    ScriptedControl, ScriptedRecv, ScriptedRejectReason, ScriptedSend, bind_scripted_peer,
    open_scripted_session_with_window, read_scripted_control, send_scripted_control,
};
use futures_util::StreamExt;
use iroh::endpoint::Connection;
use iroh::{Endpoint, SecretKey};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::time::{sleep, timeout};

/// Smaller than any control frame, so every write waits for the peer to read.
const STALLING_WINDOW: u32 = 4;

/// How long the caller waits for an answer (`HELLO_TIMEOUT` and `OFFER_ANSWER_MARGIN`
/// in `internal.rs`), and a little more.
const PAST_THE_OFFER_WINDOW: Duration = Duration::from_millis(12_500);

/// Bound on anything the client does without waiting for the peer.
const PROMPTLY: Duration = Duration::from_secs(5);

const OFFER: u64 = 0x7d1c_90ab_4e26_b358;

/// `GoodbyeReason::None`, the reason of a plain hang-up.
const HUNG_UP: u32 = 3;

/// A real client and a scripted contact that has dialed it.
struct ScriptedContact {
    client: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    contact: Contact,
    states: Arc<Mutex<Vec<CallState>>>,
    _endpoint: Endpoint,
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
            contact,
            states,
            _endpoint: endpoint,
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

    async fn shut_down_promptly(&self) {
        timeout(PROMPTLY, self.client.telepathy.shutdown())
            .await
            .expect("shutdown must not wait for the peer to read");
    }
}

/// Reads the keep-alive a session starts with, so the next frame is one the test caused.
async fn read_keep_alive(recv: &mut ScriptedRecv) {
    timeout(PROMPTLY, recv.next())
        .await
        .expect("the session starts with a keep-alive")
        .expect("the control stream stays open")
        .expect("read the keep-alive");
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
