use super::{call_ended, next_offer, scripted_callee};
use crate::harness::{
    ScriptedControl, ScriptedRecv, init_test_tracing, read_scripted_control_within,
    send_scripted_control, wait_for_connected,
};
use futures_util::SinkExt;
use std::time::Duration;
use tokio::time::Instant;

/// What a scripted callee reads within two seconds, for a caller that ends its offer.
async fn said_within_two_seconds(recv: &mut ScriptedRecv) -> Vec<ScriptedControl> {
    let mut said = Vec::new();
    let until = Instant::now() + Duration::from_secs(2);
    while let Some(message) =
        read_scripted_control_within(recv, until.saturating_duration_since(Instant::now())).await
    {
        said.push(message);
    }
    said
}

/// The callee answered, so it is in the call. The caller cannot use the answer and has to
/// leave in a way that ends the callee's call.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_04_a_caller_that_refuses_an_answer_withdraws_its_offer() {
    init_test_tracing();
    let mut fixture = scripted_callee("Božena Němcová", "Thabo Mokoena").await;
    let caller = &fixture.caller;

    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    let offer_id = next_offer(&mut fixture.recv).await;
    let unusable_answer = ScriptedControl::HelloAck {
        sample_rate: 48_000,
        codec_enabled: true,
        vbr: true,
        residual_bits: 9.0,
        offer_id,
    };
    send_scripted_control(&mut fixture.send, unusable_answer).await;

    let said = said_within_two_seconds(&mut fixture.recv).await;
    let end = call_ended(&fixture.caller_states);
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(said, [ScriptedControl::Withdraw { offer_id }]);
    let unexpected = format!(
        "Received an unexpected message from {}",
        fixture.callee.nickname()
    );
    assert_eq!(end, Some((unexpected, true)));
}

/// The callee's prompt is still open when the caller reads something it cannot decode and
/// ends its call.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_04_a_caller_that_cannot_read_the_callee_withdraws_its_offer() {
    init_test_tracing();
    let mut fixture = scripted_callee("Siobhán Ó Ceallaigh", "Lương Văn Hải").await;
    let caller = &fixture.caller;

    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    let offer_id = next_offer(&mut fixture.recv).await;
    let no_message_has_this_tag = tokio_util::bytes::Bytes::from_static(&[0xff; 4]);
    fixture.send.send(no_message_has_this_tag).await.unwrap();

    let said = said_within_two_seconds(&mut fixture.recv).await;
    let end = call_ended(&fixture.caller_states);
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(said, [ScriptedControl::Withdraw { offer_id }]);
    assert_eq!(
        end,
        Some(("The call ended unexpectedly".to_string(), false))
    );
}

/// The call runs when the app reads something it cannot decode and ends its side of it.
/// The peer is still in the call.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_13_a_call_that_ends_on_an_unreadable_message_says_goodbye() {
    /// `GoodbyeReason::Error`.
    const ERROR: u32 = 2;
    init_test_tracing();
    let mut fixture = scripted_callee("Zsófia Horváth", "Chukwuemeka Nwosu").await;
    let caller = &fixture.caller;
    caller.telepathy.start_call(&fixture.callee).await.unwrap();
    let offer_id = next_offer(&mut fixture.recv).await;
    send_scripted_control(&mut fixture.send, ScriptedControl::hello_ack(offer_id)).await;
    wait_for_connected(&fixture.caller_states, "the call").await;

    let no_message_has_this_tag = tokio_util::bytes::Bytes::from_static(&[0xff; 4]);
    fixture.send.send(no_message_has_this_tag).await.unwrap();

    let said = said_within_two_seconds(&mut fixture.recv).await;
    let end = call_ended(&fixture.caller_states);
    caller.telepathy.shutdown().await;
    fixture.endpoint.close().await;

    assert_eq!(said, [ScriptedControl::Goodbye { reason: ERROR }]);
    assert_eq!(
        end,
        Some(("The call ended unexpectedly".to_string(), false))
    );
}
