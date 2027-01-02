use super::{call_ended, holds_within, next_offer, scripted_callee, slot_state};
use crate::harness::{
    ScriptedControl, ScriptedRejectReason, call_state_snapshot, init_test_tracing,
    read_scripted_control, read_scripted_control_within, send_scripted_control, wait_for_connected,
    wait_for_slot_idle,
};
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::CallState;

#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_late_answers_for_an_earlier_offer_leave_the_current_offer_ringing() {
    init_test_tracing();
    let mut fixture = scripted_callee("Zoë Castellanos", "Ngozi Adébáyọ̀").await;
    let caller = &fixture.caller;
    let callee_peer = fixture.callee.get_peer_id();

    caller
        .telepathy
        .start_call(&fixture.callee)
        .await
        .expect("the caller places its first offer");
    let first_offer = next_offer(&mut fixture.recv).await;
    caller.telepathy.end_call().await;
    wait_for_slot_idle(caller, &callee_peer.to_string()).await;

    fixture.caller_states.lock().unwrap().clear();
    caller
        .telepathy
        .start_call(&fixture.callee)
        .await
        .expect("the caller places its second offer");
    let second_offer = next_offer(&mut fixture.recv).await;
    assert_ne!(
        second_offer, first_offer,
        "precondition: a new call is a new offer"
    );
    assert_eq!(slot_state(caller), CallSlotState::PendingOutgoing);

    // The callee's answers to the first offer arrive only now.
    for late in [
        ScriptedControl::Reject {
            offer_id: first_offer,
            reason: ScriptedRejectReason::Declined,
        },
        ScriptedControl::Busy {
            offer_id: first_offer,
        },
        ScriptedControl::hello_ack(first_offer),
    ] {
        send_scripted_control(&mut fixture.send, late).await;
    }
    let disturbed = holds_within(
        || {
            slot_state(caller) != CallSlotState::PendingOutgoing
                || !call_state_snapshot(&fixture.caller_states).is_empty()
        },
        Duration::from_millis(1500),
    )
    .await;
    let disturbed_states = call_state_snapshot(&fixture.caller_states);
    let disturbed_slot = slot_state(caller);
    // The caller withdrew the first offer, so nobody is in a call that it would have to end.
    let said = read_scripted_control_within(&mut fixture.recv, Duration::from_millis(100)).await;

    // The answer to the live offer still ends it.
    send_scripted_control(
        &mut fixture.send,
        ScriptedControl::Reject {
            offer_id: second_offer,
            reason: ScriptedRejectReason::Declined,
        },
    )
    .await;
    let ended = holds_within(
        || call_ended(&fixture.caller_states).is_some(),
        Duration::from_secs(5),
    )
    .await;
    let final_states = call_state_snapshot(&fixture.caller_states);

    if !ended {
        caller.telepathy.end_call().await;
    }
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert!(
        !disturbed,
        "late answers for offer {first_offer:#x} changed the caller's live offer \
         {second_offer:#x}: slot {disturbed_slot:?}, call states {disturbed_states:?}"
    );
    assert_eq!(said, None, "the caller answered a late answer");
    assert!(ended, "the Reject for the live offer must end it");
    let declined = format!("{} did not accept the call", fixture.callee.nickname());
    assert!(
        matches!(
            final_states.as_slice(),
            [CallState::CallEnded(message, true)] if *message == declined
        ),
        "the live offer ends once, as declined; call states {final_states:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_caller_hang_up_withdraws_its_offer_by_id() {
    init_test_tracing();
    let mut fixture = scripted_callee("Ingrid Þórsdóttir", "Mateus São João").await;
    let caller = &fixture.caller;

    caller
        .telepathy
        .start_call(&fixture.callee)
        .await
        .expect("the caller places an offer");
    let offer = next_offer(&mut fixture.recv).await;
    caller.telepathy.end_call().await;
    let withdrawal = read_scripted_control(&mut fixture.recv).await;
    wait_for_slot_idle(caller, &fixture.callee.get_peer_id().to_string()).await;

    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(
        withdrawal,
        ScriptedControl::Withdraw { offer_id: offer },
        "hanging up on an unanswered offer must withdraw that offer"
    );
}

/// The callee wrote these messages before reading the caller's hang-up.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_01_messages_of_the_previous_call_leave_the_next_offer_waiting() {
    init_test_tracing();
    let mut fixture = scripted_callee("Aoife Ní Bhriain", "Kwabena Owusu-Ansah").await;
    let caller = &fixture.caller;
    let callee_peer = fixture.callee.get_peer_id().to_string();

    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    let first_offer = next_offer(&mut fixture.recv).await;
    send_scripted_control(&mut fixture.send, ScriptedControl::hello_ack(first_offer)).await;
    wait_for_connected(&fixture.caller_states, "the first call").await;
    caller.telepathy.end_call().await;
    wait_for_slot_idle(caller, &callee_peer).await;

    fixture.caller_states.lock().unwrap().clear();
    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    let second_offer = next_offer(&mut fixture.recv).await;
    let late_chat = ScriptedControl::Chat {
        text: "Vergiss den Schlüssel nicht 🔑".into(),
        attachments: vec![],
    };
    // `VideoMessage::Stop(VideoTerminalReason::Teardown)` at revision one.
    let late_share_stop = ScriptedControl::Video {
        session_id: [0x5c; 16],
        revision: 1,
        opens_session: false,
        body: vec![0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00],
    };
    let late_codec = ScriptedControl::AudioConfig {
        codec_enabled: false,
        vbr: true,
        residual_bits: 4.5,
    };
    for late in [late_chat, late_share_stop, late_codec] {
        send_scripted_control(&mut fixture.send, late).await;
    }
    send_scripted_control(&mut fixture.send, ScriptedControl::hello_ack(second_offer)).await;

    let settled = || !call_state_snapshot(&fixture.caller_states).is_empty();
    assert!(holds_within(settled, Duration::from_secs(10)).await);
    let states = call_state_snapshot(&fixture.caller_states);
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert!(
        matches!(states.as_slice(), [CallState::Connected]),
        "the second call connects: {states:?}"
    );
}
