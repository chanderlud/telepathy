use super::{
    ParkedWinningDial, call_ended, holds_within, last_words, mock_host, next_offer, slot_state,
};
use crate::harness::{
    ScriptedControl, ScriptedRejectReason, bind_scripted_peer, build_client, call_state_snapshot,
    init_test_tracing, log_lines_containing, open_scripted_session, open_scripted_session_with,
    read_scripted_control, read_scripted_control_within, send_scripted_control, shared_relay_map,
    wait_for_log_line,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact};
use tokio::time::sleep;

/// The callee's own dial is still connecting, but it would lose the collision and never
/// replace this session. The answer does not wait for it.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_an_answer_is_not_held_for_a_dial_that_would_lose() {
    init_test_tracing();
    let ParkedWinningDial {
        callee,
        accept_probe,
        endpoint,
        connection: _connection,
        mut send,
        mut recv,
        ..
    } = ParkedWinningDial::losing().await;
    let offer_id = 0x0ff3_5c0d_e000_0003;
    send_scripted_control(&mut send, ScriptedControl::hello(offer_id)).await;
    accept_probe.wait_opened().await;

    accept_probe.accept();
    // A held answer waits five seconds for the dial.
    let answer = read_scripted_control_within(&mut recv, Duration::from_secs(2)).await;
    callee.session_status_probe.release_connecting();
    callee.telepathy.shutdown().await;
    endpoint.close().await;

    assert_eq!(answer, Some(ScriptedControl::hello_ack(offer_id)));
}

/// The peer answers the user's call while a dial of the app's own is about to replace the
/// session, so the app holds the answer. The user hangs up meanwhile. The peer is in the
/// call and has to hear that, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_while_the_answer_is_held_for_the_apps_dial_tells_the_peer() {
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    init_test_tracing();
    let ParkedWinningDial {
        callee: app,
        states,
        caller: peer,
        endpoint,
        connection: _connection,
        mut send,
        mut recv,
        ..
    } = ParkedWinningDial::new().await;
    app.telepathy.start_call(&peer).await.unwrap();
    let offer_id = next_offer(&mut recv).await;
    send_scripted_control(&mut send, ScriptedControl::hello_ack(offer_id)).await;
    wait_for_log_line(
        &[
            "hello_ack_held_for_winning_dial",
            &peer.get_peer_id().to_string(),
        ],
        "the app holds the answer",
    )
    .await;

    app.telepathy.end_call().await;

    let said = read_scripted_control(&mut recv).await;
    // A withdrawal that the app still owed the peer would come ahead of the next offer.
    app.telepathy.start_call(&peer).await.unwrap();
    let next = read_scripted_control(&mut recv).await;
    let connected = call_state_snapshot(&states)
        .iter()
        .any(|state| matches!(state, CallState::Connected));
    app.session_status_probe.release_connecting();
    app.telepathy.shutdown().await;
    endpoint.close().await;

    assert_eq!(said, ScriptedControl::Goodbye { reason: HUNG_UP });
    assert!(
        matches!(next, ScriptedControl::Hello { offer_id: later, .. } if later != offer_id),
        "the app says nothing more of the call the user left: {next:?}"
    );
    assert!(!connected, "the call the user left never starts");
}

/// The peer answered and is in the call while the app holds the answer for its own dial.
/// The user then blocks the peer or removes the contact, which ends the call and the
/// session together. A goodbye for a stopped session would keep the peer waiting for the
/// call to come again. Returns the end of the call that the user heard.
async fn the_end_of_a_peer_whose_answer_is_held_hangs_up_on_it(
    block: bool,
) -> Option<(String, bool)> {
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    init_test_tracing();
    let ParkedWinningDial {
        callee: app,
        states,
        caller: peer,
        endpoint,
        connection: _connection,
        mut send,
        mut recv,
        ..
    } = ParkedWinningDial::new().await;
    app.telepathy.start_call(&peer).await.unwrap();
    let offer_id = next_offer(&mut recv).await;
    send_scripted_control(&mut send, ScriptedControl::hello_ack(offer_id)).await;
    wait_for_log_line(
        &[
            "hello_ack_held_for_winning_dial",
            &peer.get_peer_id().to_string(),
        ],
        "the app holds the answer",
    )
    .await;

    if block {
        app.telepathy.block_peer(peer.get_peer_id()).await;
    } else {
        app.telepathy.stop_session(&peer).await;
    }

    let said = last_words(&mut recv).await;
    let end = call_ended(&states);
    app.session_status_probe.release_connecting();
    app.telepathy.shutdown().await;
    endpoint.close().await;

    assert_eq!(said, [ScriptedControl::Goodbye { reason: HUNG_UP }]);
    end
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_24_blocking_a_peer_whose_answer_is_held_hangs_up_on_it() {
    let end = the_end_of_a_peer_whose_answer_is_held_hangs_up_on_it(true).await;
    assert_eq!(end, None, "a block ends the call without an event");
}

#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_24_removing_a_contact_whose_answer_is_held_hangs_up_on_it() {
    the_end_of_a_peer_whose_answer_is_held_hangs_up_on_it(false).await;
}

/// The user accepted the peer's offer, and the app holds its answer for its own dial when
/// the user blocks the peer. The caller hears that its offer is declined, as after a
/// hang-up.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_24_blocking_a_caller_whose_answer_is_held_declines_its_offer() {
    init_test_tracing();
    let ParkedWinningDial {
        callee: app,
        accept_probe,
        caller: peer,
        endpoint,
        connection: _connection,
        mut send,
        mut recv,
        ..
    } = ParkedWinningDial::new().await;
    let offer_id = 0x0ff3_5c0d_e000_0024;
    send_scripted_control(&mut send, ScriptedControl::hello(offer_id)).await;
    accept_probe.wait_opened().await;
    accept_probe.accept();
    wait_for_log_line(
        &[
            "hello_ack_held_for_winning_dial",
            &peer.get_peer_id().to_string(),
        ],
        "the app holds its answer",
    )
    .await;

    app.telepathy.block_peer(peer.get_peer_id()).await;

    let said = last_words(&mut recv).await;
    app.session_status_probe.release_connecting();
    app.telepathy.shutdown().await;
    endpoint.close().await;

    let declined = ScriptedControl::Reject {
        offer_id,
        reason: ScriptedRejectReason::Declined,
    };
    assert_eq!(said, [declined]);
}

/// The block and the peer's answer cross. The app reads the answer before the block, after
/// it or never, and the peer is in the call from its answer on. So it has to hear the end
/// every time: the offer withdrawn, or a hang-up. Each round blocks another contact a
/// little later after its answer.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_24_a_block_that_crosses_the_peers_answer_ends_the_peers_call() {
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    init_test_tracing();
    let relay_map = shared_relay_map();
    let app_key = SecretKey::generate();
    let app_id = app_key.public();
    let app = build_client(
        relay_map,
        app_key,
        Vec::new(),
        &CodecConfig::new(true, true, 5.0),
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let mut left_in_the_call = Vec::new();
    for round in 0..24 {
        let peer_key = SecretKey::generate();
        let peer_id = peer_key.public();
        let peer = Contact::new(format!("Ngozi Adeyemi {round}"), peer_id.to_string()).unwrap();
        app.telepathy.update_contact(&peer);
        let endpoint = bind_scripted_peer(relay_map, peer_key).await;
        let (_connection, mut send, mut recv) = open_scripted_session(&endpoint, app_id).await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while app.telepathy.session_id(&peer_id).await.is_none() {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the app admits its contact's session");
        app.telepathy.start_call(&peer).await.unwrap();
        let offer_id = next_offer(&mut recv).await;
        send_scripted_control(&mut send, ScriptedControl::hello_ack(offer_id)).await;
        // The answer takes a few hundred microseconds to arrive, less than a timer measures.
        let block_at = std::time::Instant::now() + Duration::from_micros(40 * round);
        while std::time::Instant::now() < block_at {
            std::hint::spin_loop();
        }

        app.telepathy.block_peer(peer_id).await;

        let said = last_words(&mut recv).await;
        let withdrawn = [ScriptedControl::Withdraw { offer_id }];
        let hung_up = [ScriptedControl::Goodbye { reason: HUNG_UP }];
        if said != withdrawn && said != hung_up {
            left_in_the_call.push((round, said));
        }
        endpoint.close().await;
    }
    app.telepathy.shutdown().await;

    assert!(
        left_in_the_call.is_empty(),
        "rounds in which the peer did not hear the end of its call: {left_in_the_call:?}"
    );
}

/// The user hangs up while the app holds the peer's answer, and the peer, which is in the
/// call, hangs up in the same moment. Its goodbye arrives during the user's next call.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_24_a_goodbye_that_crosses_the_hang_up_on_a_held_answer_leaves_the_next_call() {
    /// `GoodbyeReason::None`.
    const HUNG_UP: u32 = 3;
    init_test_tracing();
    let ParkedWinningDial {
        callee: app,
        states,
        caller: peer,
        endpoint,
        connection: _connection,
        mut send,
        mut recv,
        ..
    } = ParkedWinningDial::new().await;
    let held = [
        "hello_ack_held_for_winning_dial",
        &peer.get_peer_id().to_string(),
    ];
    app.telepathy.start_call(&peer).await.unwrap();
    let offer_id = next_offer(&mut recv).await;
    send_scripted_control(&mut send, ScriptedControl::hello_ack(offer_id)).await;
    wait_for_log_line(&held, "the app holds the answer").await;
    app.telepathy.end_call().await;

    app.telepathy.start_call(&peer).await.unwrap();
    let next_offer_id = next_offer(&mut recv).await;
    send_scripted_control(&mut send, ScriptedControl::Goodbye { reason: HUNG_UP }).await;
    send_scripted_control(&mut send, ScriptedControl::hello_ack(next_offer_id)).await;

    // The app holds this answer too, which shows that it read it as one.
    let answered = holds_within(
        || log_lines_containing(&held).len() == 2,
        Duration::from_secs(5),
    )
    .await;
    let end = call_ended(&states);
    app.session_status_probe.release_connecting();
    app.telepathy.shutdown().await;
    endpoint.close().await;

    assert!(
        answered,
        "the goodbye for the call the user left ended the next one: {end:?}"
    );
}

/// Both users call each other and the peer hangs up, on a connection that waits, while the app
/// holds its answer for a dial of its own that is about to win. The app must not start the call
/// of a peer that has left. The user's own call goes on, and the peer can still take it.
#[tokio::test(flavor = "multi_thread")]
async fn a_crossing_offer_withdrawn_before_the_held_answer_leaves_the_users_call() {
    crossing_offer_withdrawn_before_the_held_answer(0).await;
}

/// The same when the peer then withdraws more offers than the app remembers, so it has
/// forgotten the one that it is about to answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawn_crossing_offer_is_not_answered_once_it_is_forgotten() {
    /// `INCOMING_OFFERS_PER_PEER` in `directory/offers/incoming.rs`.
    const OFFERS_REMEMBERED: u64 = 16;
    crossing_offer_withdrawn_before_the_held_answer(OFFERS_REMEMBERED).await;
}

async fn crossing_offer_withdrawn_before_the_held_answer(later_withdrawals: u64) {
    init_test_tracing();
    const CROSSING: u64 = 0x0ff3_5c0d_e000_0002;
    for _ in 0..20 {
        let ParkedWinningDial {
            callee,
            callee_id: app,
            states,
            caller,
            endpoint,
            connection: first,
            send: _first_send,
            mut recv,
            ..
        } = ParkedWinningDial::new().await;
        let peer = caller.get_peer_id().to_string();
        callee.telepathy.start_call(&caller).await.unwrap();
        let ScriptedControl::Hello { offer_id: own, .. } = read_scripted_control(&mut recv).await
        else {
            panic!("the app offers the user's call");
        };

        // The peer's offer waits on a second connection, which takes over with the user's call.
        // It finds both and takes either first.
        let offer = ScriptedControl::hello(CROSSING);
        let (second, mut send, mut recv) = open_scripted_session_with(&endpoint, app, offer).await;
        wait_for_log_line(
            &["session_candidate_message_buffered", &peer],
            "the second connection waits with the offer",
        )
        .await;
        first.close(0_u32.into(), b"the peer moved");
        let held = holds_within(
            || !log_lines_containing(&["hello_ack_held_for_winning_dial", &peer]).is_empty(),
            Duration::from_secs(5),
        );
        let holds_its_answer = tokio::select! {
            held = held => held,
            // The user's own offer went first, and the app answers the peer's at once.
            _ = read_scripted_control(&mut recv) => false,
        };
        if !holds_its_answer {
            callee.telepathy.shutdown().await;
            endpoint.close().await;
            continue;
        }

        let withdrawal = ScriptedControl::Withdraw { offer_id: CROSSING };
        let mut third = open_scripted_session_with(&endpoint, app, withdrawal).await;
        for later in 1..=later_withdrawals {
            let offer_id = CROSSING + later;
            send_scripted_control(&mut third.1, ScriptedControl::Withdraw { offer_id }).await;
        }
        let last = (CROSSING + later_withdrawals).to_string();
        wait_for_log_line(
            &["session_candidate_offer_withdrawn", &peer, &last],
            "the third connection is read",
        )
        .await;

        // The app holds an answer for up to five seconds.
        let next = read_scripted_control_within(&mut recv, Duration::from_secs(10)).await;
        assert!(
            matches!(next, Some(ScriptedControl::Hello { offer_id, .. }) if offer_id == own),
            "the user's call goes on with its own offer: {next:?}"
        );
        assert_eq!(slot_state(&callee), CallSlotState::PendingOutgoing);
        send_scripted_control(&mut send, ScriptedControl::hello_ack(own)).await;
        let connected = || {
            call_state_snapshot(&states)
                .iter()
                .any(|state| matches!(state, CallState::Connected))
        };
        assert!(holds_within(connected, Duration::from_secs(10)).await);
        assert_eq!(call_ended(&states), None);
        callee.telepathy.shutdown().await;
        endpoint.close().await;
        drop((second, third));
        return;
    }
    panic!("the app never took the peer's offer first");
}
