use super::{
    ParkedWinningDial, SESSION_REPLACED, call_ended, last_words, mock_host, next_offer,
    ordered_keys, scripted_callee, wait_connected_to,
};
use crate::harness::{
    ScriptedControl, accept_scripted_stream, bind_scripted_peer, build_client, init_test_tracing,
    open_scripted_session, read_scripted_control, send_scripted_control, shared_relay_map,
    wait_for_connected, wait_for_log_line,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_core::types::{CodecConfig, Contact};
use tokio::time::sleep;

/// The callee announces that its own dial replaced the session, but the new connection
/// takes longer to arrive than any short grace.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_caller_keeps_its_offer_until_a_slow_replacement_arrives() {
    init_test_tracing();
    let mut callee = scripted_callee("Alicja Wiśniewska", "Bartholomew O'Neill").await;
    let caller_id = callee.caller_id;
    callee
        .caller
        .telepathy
        .start_call(&callee.callee)
        .await
        .expect("the caller places the offer");
    let offer = next_offer(&mut callee.recv).await;

    callee.lose_session().await;
    sleep(Duration::from_secs(2)).await;
    let early_end = call_ended(&callee.caller_states);
    let (_replacement, mut send, mut recv) =
        open_scripted_session(&callee.endpoint, caller_id).await;

    assert_eq!(early_end, None, "the caller gave up on an offer in time");
    assert_eq!(next_offer(&mut recv).await, offer, "the same offer returns");
    send_scripted_control(&mut send, ScriptedControl::hello_ack(offer)).await;
    wait_for_connected(&callee.caller_states, "the re-driven call").await;

    callee.caller.telepathy.end_call().await;
    callee.caller.telepathy.shutdown().await;
    callee.endpoint.close().await;
}

/// The callee's prompt is parked for the replacement, so the withdrawal must be the first
/// thing said on it. The caller is free at once, here to join a room with the same peer.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_hang_up_between_sessions_is_withdrawn_on_the_replacement() {
    init_test_tracing();
    let mut callee = scripted_callee("Ingrid Sørensen", "Tomás Ortega").await;
    let caller_id = callee.caller_id;
    callee
        .caller
        .telepathy
        .start_call(&callee.callee)
        .await
        .expect("the caller places the offer");
    let offer = next_offer(&mut callee.recv).await;
    callee.lose_session().await;

    callee.caller.telepathy.end_call().await;
    let mut members = vec![caller_id.to_string(), callee.callee.peer_id()];
    members.sort();
    callee
        .caller
        .telepathy
        .join_room(members)
        .await
        .expect("the hang-up frees the caller for a room at once");
    let (_replacement, _send, mut recv) = open_scripted_session(&callee.endpoint, caller_id).await;

    assert_eq!(
        read_scripted_control(&mut recv).await,
        ScriptedControl::Withdraw { offer_id: offer }
    );
    callee.caller.telepathy.end_call().await;
    callee.caller.telepathy.shutdown().await;
    callee.endpoint.close().await;
}

/// Each round hangs up a little later: before the replacement starts, before it sends the
/// offer again, or after.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_hang_up_while_the_replacement_takes_over_is_always_withdrawn() {
    const ROUNDS: u32 = 40;
    init_test_tracing();
    let mut callee = scripted_callee("Ingrid Sørensen", "Tomás Ortega").await;
    let callee_id = callee.callee.get_peer_id();
    let mut unheard = Vec::new();
    for round in 0..ROUNDS {
        let caller = &callee.caller.telepathy;
        caller.start_call(&callee.callee).await.unwrap();
        let offer = next_offer(&mut callee.recv).await;
        let replaced = caller.session_id(&callee_id).await;
        callee.lose_session().await;

        let after_takeover = Duration::from_micros(50) * round;
        let caller = &callee.caller.telepathy;
        let hang_up = async {
            loop {
                let current = caller.session_id(&callee_id).await;
                if current.is_some() && current != replaced {
                    break;
                }
                tokio::task::yield_now().await;
            }
            sleep(after_takeover).await;
            caller.end_call().await;
        };
        let ((connection, send, recv), ()) = tokio::join!(
            open_scripted_session(&callee.endpoint, callee.caller_id),
            hang_up
        );
        (callee.connection, callee.send, callee.recv) = (connection, send, recv);

        let withdrawal = ScriptedControl::Withdraw { offer_id: offer };
        let heard = tokio::time::timeout(Duration::from_secs(2), async {
            while read_scripted_control(&mut callee.recv).await != withdrawal {}
        })
        .await;
        if heard.is_err() {
            unheard.push(after_takeover);
        }
    }
    callee.caller.telepathy.shutdown().await;
    callee.endpoint.close().await;
    assert!(
        unheard.is_empty(),
        "the callee keeps ringing after hang-ups this long after the takeover: {unheard:?}"
    );
}

/// The callee's dial replaces the session that carries the user's offer, and the app sends
/// the offer again on the new one. The call goes on, so the replaced session must not
/// withdraw the offer, which would close the callee's prompt for good.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_24_an_offer_on_a_session_the_callees_dial_replaced_is_not_withdrawn() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    // The dial of the lower key wins, so the peer's second connection replaces its first.
    let (peer_key, app_key) = ordered_keys();
    let app_id = app_key.public();
    let peer = Contact::new("Whetu Tāwhiri".into(), peer_key.public().to_string()).unwrap();
    let app = build_client(
        relay_map,
        app_key,
        vec![peer.clone()],
        &CodecConfig::new(true, true, 5.0),
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let endpoint = bind_scripted_peer(relay_map, peer_key).await;
    let (_replaced, _replaced_send, mut replaced_recv) =
        open_scripted_session(&endpoint, app_id).await;
    wait_connected_to(&app, &peer.get_peer_id()).await;
    app.telepathy.start_call(&peer).await.unwrap();
    let offer_id = next_offer(&mut replaced_recv).await;

    let (_winner, _winner_send, mut winner_recv) = open_scripted_session(&endpoint, app_id).await;

    let said_on_the_replaced_session = last_words(&mut replaced_recv).await;
    let offered_again = next_offer(&mut winner_recv).await;
    app.telepathy.end_call().await;
    app.telepathy.shutdown().await;
    endpoint.close().await;

    assert_eq!(said_on_the_replaced_session, []);
    assert_eq!(offered_again, offer_id);
}

/// A dial of the app's own replaces the session that carries the user's offer. The callee
/// hears that the offer comes again. With `answered` it has accepted the offer by then,
/// and the app holds that answer for its dial.
async fn an_offer_on_a_session_the_callers_dial_replaced_says_so(answered: bool) {
    init_test_tracing();
    let ParkedWinningDial {
        callee: app,
        caller: peer,
        endpoint,
        connection: _replaced,
        mut send,
        mut recv,
        ..
    } = ParkedWinningDial::new().await;
    app.telepathy.start_call(&peer).await.unwrap();
    let offer = next_offer(&mut recv).await;
    if answered {
        send_scripted_control(&mut send, ScriptedControl::hello_ack(offer)).await;
        wait_for_log_line(
            &[
                "hello_ack_held_for_winning_dial",
                &peer.get_peer_id().to_string(),
            ],
            "the app holds the answer",
        )
        .await;
    }

    app.session_status_probe.release_connecting();
    let winner = tokio::time::timeout(Duration::from_secs(5), async {
        endpoint.accept().await.unwrap().await.unwrap()
    })
    .await
    .expect("accept the app's winning dial");
    let said_on_the_replaced_session = read_scripted_control(&mut recv).await;
    let (_winner_send, mut winner_recv) = accept_scripted_stream(&winner).await;
    let offered_again = next_offer(&mut winner_recv).await;
    app.telepathy.end_call().await;
    app.telepathy.shutdown().await;
    endpoint.close().await;

    let replaced = ScriptedControl::Goodbye {
        reason: SESSION_REPLACED,
    };
    assert_eq!(said_on_the_replaced_session, replaced);
    assert_eq!(offered_again, offer);
}

/// The callee keeps its prompt until the offer comes again.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_an_offer_on_a_session_the_callers_dial_replaced_says_so() {
    an_offer_on_a_session_the_callers_dial_replaced_says_so(false).await;
}

/// The callee is in the call, and keeps it for the offer that comes again.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_an_answer_held_on_a_session_the_callers_dial_replaced_says_so() {
    an_offer_on_a_session_the_callers_dial_replaced_says_so(true).await;
}
