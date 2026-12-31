use super::{HUNG_UP, OFFER, PROMPTLY, ScriptedCall};
use crate::harness::{
    ScriptedControl, ScriptedRejectReason, call_state_snapshot, log_lines_containing,
    open_scripted_session, read_scripted_control, room_leave_count, wait_for_log_line,
    wait_for_room_join_count, wait_for_room_leave_count,
};
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use tokio::time::{Instant, sleep};

/// Size of an audio keepalive (`KEEP_ALIVE_PACKET_SIZE` in `media/connections/packet.rs`).
const KEEP_ALIVE_PACKET_SIZE: usize = 5;

/// The peer's offer for a room.
fn room_offer(room_hash: u64) -> ScriptedControl {
    ScriptedControl::Hello {
        ringtone: None,
        sample_rate: 48_000,
        codec_enabled: true,
        vbr: true,
        residual_bits: 5.0,
        room_hash: Some(room_hash),
        offer_id: OFFER,
    }
}

/// The peer's refusal of an offer for a room it is not in.
const fn not_in_room(offer_id: u64) -> ScriptedControl {
    ScriptedControl::Reject {
        offer_id,
        reason: ScriptedRejectReason::Declined,
    }
}

/// The user joins a room with the scripted peer. Returns the room hash and the offer id
/// the app sent, with the room negotiation waiting for the peer's answer.
async fn offer_room(call: &mut ScriptedCall) -> (u64, u64) {
    let members = vec![
        call.caller.get_peer_id().to_string(),
        call.callee_id.to_string(),
    ];
    call.callee.telepathy.join_room(members).await.unwrap();
    loop {
        if let ScriptedControl::Hello {
            room_hash: Some(room_hash),
            offer_id,
            ..
        } = read_scripted_control(&mut call.recv).await
        {
            return (room_hash, offer_id);
        }
    }
}

/// The room offer is refused like any offer for a room the user is not in. The contact is
/// in that room, so the user's call ends as busy at once, whether or not the contact
/// answers.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_direct_call_ends_as_busy_when_a_room_offer_crosses_it() {
    for mut call in [
        ScriptedCall::connected().await,
        ScriptedCall::connected_sorting_last().await,
    ] {
        let own_offer = call.place_call().await;

        call.send(room_offer(0x0bad_c0de)).await;

        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            not_in_room(OFFER)
        );
        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            ScriptedControl::Withdraw {
                offer_id: own_offer
            },
            "a contact that has left its room must not ring for the call"
        );
        // Releasing the slot and delivering the frontend event are separate steps.
        call.hears_one_end().await;
        assert_eq!(call.slot(), CallSlotState::Idle);
        call.assert_only_heard_busy();

        // A newer contact says Busy as well, which changes nothing.
        call.send(ScriptedControl::Busy {
            offer_id: own_offer,
        })
        .await;
        call.assert_silent().await;
        call.assert_only_heard_busy();
        call.assert_no_audio_opened();
        call.shut_down().await;
    }
}

/// Checks that the app gave up its own offer and then says nothing but that offer's room
/// again, which the member that dials a room repeats for a member that has not joined.
async fn assert_own_offer_ended(call: &mut ScriptedCall, own_offer: u64) {
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw {
            offer_id: own_offer
        },
        "the offer for the other call cannot be answered any more"
    );
    // A newer peer refuses the offer as well, which changes nothing.
    call.send(not_in_room(own_offer)).await;
    call.assert_only_offers_its_room_again().await;
}

/// SESS-03: the user is joining a room when a member calls directly. The caller hears
/// that the user is busy, as it would a moment later, and the user's room goes on.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_room_does_not_accept_a_crossing_direct_call() {
    for mut call in [
        ScriptedCall::connected().await,
        ScriptedCall::connected_sorting_last().await,
    ] {
        let (_, own_offer) = offer_room(&mut call).await;

        call.send(ScriptedControl::hello(OFFER)).await;

        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            ScriptedControl::Busy { offer_id: OFFER }
        );
        assert_own_offer_ended(&mut call, own_offer).await;
        assert_eq!(call.slot(), CallSlotState::RoomCall);
        assert_eq!(call.room_joins(), 0);
        assert_eq!(call.prompts_opened(), 0);
        assert_eq!(call.ends_heard(), 0, "the user's room goes on");
        call.shut_down().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_room_does_not_admit_a_member_offering_another_room() {
    for mut call in [
        ScriptedCall::connected().await,
        ScriptedCall::connected_sorting_last().await,
    ] {
        let (room_hash, own_offer) = offer_room(&mut call).await;

        call.send(room_offer(room_hash ^ 1)).await;

        assert_eq!(
            read_scripted_control(&mut call.recv).await,
            not_in_room(OFFER)
        );
        assert_own_offer_ended(&mut call, own_offer).await;
        assert_eq!(call.slot(), CallSlotState::RoomCall);
        assert_eq!(call.room_joins(), 0);
        call.shut_down().await;
    }
}

/// SESS-03, control: two offers for the same room still join it, whichever side gives way.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_control_crossing_offers_for_the_same_room_join_it() {
    // The app sorts first and answers the peer's offer.
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (room_hash, _) = offer_room(&mut call).await;
    call.send(room_offer(room_hash)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::hello_ack(OFFER)
    );
    call.shut_down().await;

    // The app sorts last and waits for the peer's answer to its own offer.
    let mut call = ScriptedCall::connected().await;
    let (room_hash, own_offer) = offer_room(&mut call).await;
    call.send(room_offer(room_hash)).await;
    call.assert_silent().await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    call.assert_silent().await;
    assert_eq!(call.slot(), CallSlotState::RoomCall);
    call.shut_down().await;
}

/// A goodbye of the room's previous generation can come ahead of the member's answer, so
/// the room offer waits a moment for that answer before it gives the member up.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_offer_waits_for_the_answer_behind_a_goodbye() {
    let mut call = ScriptedCall::connected().await;
    let (_, own_offer) = offer_room(&mut call).await;
    let peer = call.caller.get_peer_id().to_string();

    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    // The answer is written a moment after the app has read the goodbye. No wait at all
    // would have ended by then, and the wait of half a second has not.
    wait_for_log_line(
        &["room_goodbye_during_negotiation_grace", &peer],
        "the app reads the goodbye",
    )
    .await;
    sleep(Duration::from_millis(50)).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;

    wait_for_room_join_count(&call.states, &peer, 1).await;
    call.shut_down().await;
}

/// No answer follows the goodbye, so the member is not in the room. The wait ends half a
/// second after the first goodbye, also while more of them arrive, and an answer that
/// comes after that joins nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_offer_gives_the_member_up_when_no_answer_follows_its_goodbye() {
    let mut call = ScriptedCall::connected().await;
    let (_, own_offer) = offer_room(&mut call).await;
    let peer = call.caller.get_peer_id().to_string();
    let gave_up = || !log_lines_containing(&["room_goodbye_grace_elapsed", &peer]).is_empty();
    // Each goodbye comes well inside the wait that the one before it would start.
    for _ in 0..10 {
        if gave_up() {
            break;
        }
        call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
            .await;
        sleep(Duration::from_millis(200)).await;
    }
    assert!(gave_up(), "more goodbyes must not extend the wait");

    call.send(ScriptedControl::hello_ack(own_offer)).await;

    wait_for_log_line(
        &["stale_offer_answer_ignored", &peer, &own_offer.to_string()],
        "the app reads the late answer",
    )
    .await;
    assert_eq!(call.room_joins(), 0, "the late answer joins nothing");
    call.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sess_03_control_an_idle_session_declines_another_rooms_offer() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    call.send(room_offer(0x0bad_c0de)).await;
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        not_in_room(OFFER)
    );
    call.shut_down().await;
}

/// An app from before the crossing decision gives way to any crossing offer and accepts
/// it, then runs the call it meant itself. Here that is a room, whose leg must end too.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_an_older_app_in_a_room_cannot_accept_a_direct_call_into_it() {
    let mut call = ScriptedCall::connected().await;
    let own_offer = call.place_call().await;

    call.send(room_offer(0x0bad_c0de)).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        not_in_room(OFFER)
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw {
            offer_id: own_offer
        }
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Goodbye { reason: HUNG_UP },
        "the older app leaves its room leg on a goodbye"
    );
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    call.hears_one_end().await;
    call.assert_only_heard_busy();
    call.assert_no_audio_opened();

    // The acceptance is answered once.
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    call.assert_silent().await;
    call.shut_down().await;
}

/// SESS-03, an older app that calls directly and accepts the user's room offer on the
/// way: the user's room must not show it as a member, and its direct call is ended.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_an_older_app_calling_directly_cannot_accept_a_room_offer() {
    let mut call = ScriptedCall::connected().await;
    let (_, own_offer) = offer_room(&mut call).await;

    call.send(ScriptedControl::hello(OFFER)).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Busy { offer_id: OFFER }
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw {
            offer_id: own_offer
        },
        "the older app ends the call it runs on this offer when it is withdrawn"
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Goodbye { reason: HUNG_UP }
    );
    call.assert_silent().await;
    assert_eq!(call.slot(), CallSlotState::RoomCall);
    assert_eq!(call.room_joins(), 0);
    assert_eq!(call.ends_heard(), 0, "the user's room goes on");
    call.shut_down().await;
}

/// SESS-03, an older app in another room that accepts the user's room offer on the way.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_an_older_app_in_another_room_cannot_accept_a_room_offer() {
    let mut call = ScriptedCall::connected().await;
    let (room_hash, own_offer) = offer_room(&mut call).await;

    call.send(room_offer(room_hash ^ 1)).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        not_in_room(OFFER)
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw {
            offer_id: own_offer
        }
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Goodbye { reason: HUNG_UP },
        "the older app leaves its room leg on a goodbye"
    );
    call.assert_silent().await;
    assert_eq!(call.slot(), CallSlotState::RoomCall);
    assert_eq!(call.room_joins(), 0);
    call.shut_down().await;
}

/// SESS-03, an older app that sorts last: it ignores the user's direct call, which
/// crossed its room offer, and never answers it. The user's call does not wait for it.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_a_direct_call_does_not_wait_for_an_older_app_that_ignores_it() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let own_offer = call.place_call().await;
    let called_at = Instant::now();

    call.send(room_offer(0x0bad_c0de)).await;

    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        not_in_room(OFFER)
    );
    assert_eq!(
        read_scripted_control(&mut call.recv).await,
        ScriptedControl::Withdraw {
            offer_id: own_offer
        }
    );
    call.wait_for_slot(CallSlotState::Idle, PROMPTLY).await;
    assert!(
        called_at.elapsed() < Duration::from_secs(2),
        "the call must not ring on for its offer window"
    );
    call.hears_one_end().await;
    call.assert_only_heard_busy();
    call.assert_silent().await;
    call.shut_down().await;
}

/// A member that left and rejoined on its session has a later leg. When its connection
/// goes away, the session's leave and the end of the output task race to retire that leg.
#[tokio::test(flavor = "multi_thread")]
async fn the_later_leg_of_a_rejoined_member_is_retired_once_with_its_connection() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (_, own_offer) = offer_room(&mut call).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    let peer = call.caller.get_peer_id().to_string();
    wait_for_room_join_count(&call.states, &peer, 1).await;
    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    wait_for_room_leave_count(&call.states, &peer, 1).await;
    let offer = call.read_offer().await;
    call.send(ScriptedControl::hello_ack(offer)).await;
    wait_for_room_join_count(&call.states, &peer, 2).await;

    call.connection.close(0_u32.into(), b"the member went");
    wait_for_room_leave_count(&call.states, &peer, 2).await;

    (call.connection, call.send, call.recv) =
        open_scripted_session(&call.endpoint, call.callee_id).await;
    let offer = call.read_offer().await;
    call.send(ScriptedControl::hello_ack(offer)).await;
    wait_for_room_join_count(&call.states, &peer, 3).await;
    assert_eq!(
        room_leave_count(&call_state_snapshot(&call.states), &peer),
        2
    );
    call.shut_down().await;
}

/// A member leaves and joins again on one connection while the room is muted, so nothing is
/// sent in between.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_rejoins_a_muted_room_hears_it_after_unmute() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    call.callee.telepathy.set_muted(true);
    let (_, own_offer) = offer_room(&mut call).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    let peer = call.caller.get_peer_id().to_string();
    wait_for_room_join_count(&call.states, &peer, 1).await;
    for rejoined in 1..=2 {
        call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
            .await;
        wait_for_room_leave_count(&call.states, &peer, rejoined).await;
        let offer = call.read_offer().await;
        call.send(ScriptedControl::hello_ack(offer)).await;
        wait_for_room_join_count(&call.states, &peer, rejoined + 1).await;
    }

    call.callee.telepathy.set_muted(false);

    let audio = async {
        while call.connection.read_datagram().await.unwrap().len() == KEEP_ALIVE_PACKET_SIZE {}
    };
    tokio::time::timeout(PROMPTLY, audio)
        .await
        .expect("the member must hear the room");
    call.shut_down().await;
}

/// A member that left keeps its connection, so only the room can stop sending to it.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_left_a_room_gets_no_more_of_its_audio() {
    let mut call = ScriptedCall::connected_sorting_last().await;
    let (_, own_offer) = offer_room(&mut call).await;
    call.send(ScriptedControl::hello_ack(own_offer)).await;
    let peer = call.caller.get_peer_id().to_string();
    wait_for_room_join_count(&call.states, &peer, 1).await;
    tokio::time::timeout(PROMPTLY, call.connection.read_datagram())
        .await
        .expect("the member hears the room")
        .unwrap();

    call.send(ScriptedControl::Goodbye { reason: HUNG_UP })
        .await;
    wait_for_room_leave_count(&call.states, &peer, 1).await;

    // What was on its way still arrives. A room that kept sending would never pause.
    let quiet = async {
        let pause = Duration::from_secs(1);
        while let Ok(packet) = tokio::time::timeout(pause, call.connection.read_datagram()).await {
            packet.expect("the member stays connected");
        }
    };
    tokio::time::timeout(PROMPTLY, quiet)
        .await
        .expect("the member left and still hears the room");
    call.shut_down().await;
}
