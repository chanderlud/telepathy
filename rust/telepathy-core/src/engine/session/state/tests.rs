use super::*;
use crate::engine::call::slot::StartedCall;
use crate::engine::video::VideoControl;
use crate::types::VideoSessionId;
use futures_util::{FutureExt, poll};
use iroh::SecretKey;
use std::pin::pin;
use tokio::sync::mpsc::unbounded_channel;

pub(super) fn session() -> SessionState {
    SessionState::new(crate::engine::video::VideoSessions::new(
        String::new(),
        unbounded_channel().0,
    ))
}

/// Messages from the same call can still arrive before a crossing goodbye.
#[test]
fn a_goodbye_crosses_ours_only_once_and_only_right_after_it() {
    let state = session();
    let goodbye = ProtocolMessage::goodbye();
    let chat = ProtocolMessage::Chat {
        text: "Bis später".into(),
        attachments: Vec::new(),
    };
    let video = ProtocolMessage::video(VideoControl::ready(VideoSessionId([0x5c; 16])));
    assert!(!state.observe_peer_message(&goodbye), "none was expected");

    state.expect_crossing_goodbye();
    assert!(!state.observe_peer_message(&chat));
    assert!(!state.observe_peer_message(&video));
    assert!(!state.observe_peer_message(&ProtocolMessage::AudioConfig {
        codec_enabled: false,
        vbr: true,
        residual_bits: 4.5,
    }));
    assert!(state.observe_peer_message(&goodbye));
    assert!(!state.observe_peer_message(&goodbye), "one goodbye crosses");

    state.expect_crossing_goodbye();
    assert!(!state.observe_peer_message(&ProtocolMessage::KeepAlive));
    assert!(
        !state.observe_peer_message(&goodbye),
        "the peer wrote something else first, so its goodbye is not the crossing one"
    );
}

/// A request reaches a call's port only while that call has it open on a live session.
#[test]
fn a_call_port_is_handed_out_for_its_own_call_while_it_is_open() {
    let state = session();
    let (call, later_call) = (CallId(3), CallId(4));
    assert!(state.call_port(call).is_none());

    let mut inbox = state.open_call_port(call);
    assert_eq!(state.call_port(call).map(|port| port.owner()), Some(call));
    assert!(state.call_port(later_call).is_none());
    state.close_call_port(later_call);
    assert!(state.call_port(call).is_some(), "another call's close");

    inbox.chat.close();
    assert!(
        state.call_port(call).is_none(),
        "the controller stopped reading"
    );
    let _inbox = state.open_call_port(call);
    state.close_call_port(call);
    assert!(state.call_port(call).is_none());

    let _inbox = state.open_call_port(later_call);
    state.stop_session.cancel();
    assert!(state.call_port(later_call).is_none(), "the session stopped");
}

#[tokio::test]
async fn a_session_reports_when_it_finished_and_who_replaced_it() {
    let state = session();
    let mut finished = pin!(state.finished());
    assert!(poll!(&mut finished).is_pending());
    assert!(!state.is_finished());
    state.mark_finished();
    assert!(poll!(&mut finished).is_ready());
    assert!(state.is_finished());

    assert!(!state.was_replaced_by_outbound());
    state.mark_replaced_by_outbound();
    assert!(state.was_replaced_by_outbound());
}

/// A start permit places only the call it was issued for, and only while that call
/// still dials.
#[tokio::test]
async fn a_start_permit_places_only_its_own_dialing_call() {
    let state = session();
    let slot = CallSlot::default();
    let peer = SecretKey::generate().public();
    let StartedCall::Placed(call) = slot.start(peer) else {
        panic!("an idle slot takes the call");
    };

    state.request_start_call(CallId(call.0 + 1));
    {
        let mut requested = pin!(state.start_call_requested(&slot));
        assert!(poll!(&mut requested).is_pending(), "a permit for no call");
    }
    state.request_start_call(call);
    assert_eq!(state.start_call_requested(&slot).await, call);

    slot.hang_up(call, |_, _| {});
    state.request_start_call(call);
    let mut requested = pin!(state.start_call_requested(&slot));
    assert!(poll!(&mut requested).is_pending(), "the call is over");
}

#[tokio::test]
async fn a_torn_down_or_dropped_session_is_stopped() {
    let state = session();
    assert_eq!(state.id(), state.id);
    let stopped = state.stop_session.clone();
    state.teardown().await;
    assert!(stopped.is_cancelled());

    let state = session();
    let stopped = state.stop_session.clone();
    drop(state);
    assert!(stopped.is_cancelled());
}

#[test]
fn room_admission_and_reconcile_requests_name_their_generation() {
    let state = session();
    assert!(!state.is_admitted_to_room(7));
    state.admit_to_room(7);
    assert!(state.is_admitted_to_room(7));
    assert!(!state.is_admitted_to_room(8));
    state.leave_room(8);
    assert!(state.is_admitted_to_room(7), "leaving another generation");
    state.leave_room(7);
    assert!(!state.is_admitted_to_room(7));

    assert_eq!(state.take_room_reconcile_generation(), None);
    state.notify_room_reconcile(7);
    assert_eq!(state.take_room_reconcile_generation(), Some(7));
    assert_eq!(state.take_room_reconcile_generation(), None);
}

#[test]
fn a_room_that_ends_discards_only_a_request_to_offer_itself() {
    let session = session();
    session.notify_room_reconcile(7);
    assert!(session.discard_room_reconcile(7));
    assert_eq!(session.take_room_reconcile_generation(), None);
    assert!(!session.discard_room_reconcile(7));

    session.notify_room_reconcile(8);
    assert!(!session.discard_room_reconcile(7));
    assert!(
        session
            .reconcile_room_call
            .notified()
            .now_or_never()
            .is_some()
    );
    assert_eq!(session.take_room_reconcile_generation(), Some(8));
}

#[tokio::test]
async fn finished_room_predecessor_cannot_be_restored_after_replacement_aborts() {
    let predecessor = Arc::new(session());
    let replacement = session();

    replacement
        .defer_room_predecessor(Arc::clone(&predecessor))
        .await;
    predecessor.mark_finished();

    let predecessor = replacement.take_deferred_room_predecessor().await.unwrap();
    assert!(!predecessor.can_restore_room_predecessor());
}
