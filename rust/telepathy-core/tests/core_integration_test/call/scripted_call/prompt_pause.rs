use super::{OFFER, ScriptedCall};
use crate::harness::{
    ScriptedControl, ScriptedRejectReason, log_lines_containing, read_scripted_control,
};
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use tokio::time::{Instant, sleep};

/// How long the callee pauses a contact's prompts after the first decline
/// (`FIRST_PAUSE_MS` in `directory/offers/prompt_limit.rs`), and a little more.
const FIRST_PROMPT_PAUSE: Duration = Duration::from_millis(2_200);

#[tokio::test(flavor = "multi_thread")]
async fn a_declined_contact_cannot_raise_the_next_prompt_at_once() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.callee.telepathy.end_call().await;
    let declined = |offer_id| ScriptedControl::Reject {
        offer_id,
        reason: ScriptedRejectReason::Declined,
    };
    assert_eq!(read_scripted_control(&mut call.recv).await, declined(OFFER));
    let declined_at = Instant::now();

    call.send(ScriptedControl::hello(OFFER + 1)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        declined(OFFER + 1)
    );
    assert_eq!(
        call.prompts_opened(),
        1,
        "the user must not be asked again yet"
    );
    assert_eq!(call.slot(), CallSlotState::Idle);

    tokio::time::sleep_until(declined_at + FIRST_PROMPT_PAUSE).await;
    call.send(ScriptedControl::hello(OFFER + 2)).await;
    call.prompts.wait_opened_count(2).await;
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn offers_withdrawn_at_wire_speed_open_only_a_few_prompts() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.send(ScriptedControl::Withdraw { offer_id: OFFER })
        .await;
    for offer_id in OFFER + 1..OFFER + 20 {
        call.send(ScriptedControl::hello(offer_id)).await;
        call.send(ScriptedControl::Withdraw { offer_id }).await;
    }
    // The last offer is refused like the others, which shows all were handled.
    loop {
        if let ScriptedControl::Reject { offer_id, .. } =
            read_scripted_control(&mut call.recv).await
            && offer_id == OFFER + 19
        {
            break;
        }
    }

    let caller = call.caller.get_peer_id().to_string();
    let given_up = log_lines_containing(&["accept_prompt_offer_withdrawn", &caller]).len();
    assert_eq!(given_up, 3, "a caller may give up on three prompts");
    // One that is withdrawn before the frontend was asked never shows.
    assert!(call.prompts_opened() <= given_up);
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_contact_can_still_join_the_room() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.callee.telepathy.end_call().await;
    let declined = |offer_id| ScriptedControl::Reject {
        offer_id,
        reason: ScriptedRejectReason::Declined,
    };
    assert_eq!(read_scripted_control(&mut call.recv).await, declined(OFFER));
    let declined_at = Instant::now();
    call.callee
        .telepathy
        .join_room(vec![call.caller.get_peer_id().to_string()])
        .await
        .unwrap();
    let ScriptedControl::Hello {
        offer_id,
        room_hash: room_hash @ Some(_),
        ..
    } = read_scripted_control(&mut call.recv).await
    else {
        panic!("the app offers the room to its member");
    };
    // The caller refuses that offer and makes its own.
    call.send(declined(offer_id)).await;
    let mut offer = ScriptedControl::hello(OFFER + 1);
    if let ScriptedControl::Hello {
        room_hash: offered, ..
    } = &mut offer
    {
        *offered = room_hash;
    }

    call.send(offer).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER + 1)
    );
    assert!(
        declined_at.elapsed() < FIRST_PROMPT_PAUSE,
        "precondition: the offer must arrive while the contact's prompts are paused"
    );
    assert_eq!(call.prompts_opened(), 1);
    call.shut_down().await;
}

/// Nobody can tell the caller yet. The offer is refused without a prompt once it arrives,
/// also after the pause that follows a decline.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_declined_between_two_sessions_is_refused_when_it_arrives() {
    let mut call = ScriptedCall::connected().await;
    call.send(ScriptedControl::hello(OFFER)).await;
    call.prompts.wait_opened().await;
    call.replace_session().await;

    let started = Instant::now();
    call.callee.telepathy.end_call().await;
    assert_eq!(call.slot(), CallSlotState::Idle);
    assert!(started.elapsed() < Duration::from_secs(1));
    sleep(FIRST_PROMPT_PAUSE).await;
    call.send(ScriptedControl::hello(OFFER)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Reject {
            offer_id: OFFER,
            reason: ScriptedRejectReason::Declined,
        }
    );
    assert_eq!(call.prompts_opened(), 1);
    assert_eq!(call.ends_heard(), 0);
    call.shut_down().await;
}
