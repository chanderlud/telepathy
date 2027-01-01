//! What a handle answers from its running directory.

use super::{incoming, publish, spawn_directory, start};
use crate::engine::call::slot::{CallSlot, CallSlotState, IncomingClaim, PromptOffer};
use crate::engine::directory::tests::{OFFER, notice, session};
use crate::engine::directory::{
    Admission, CallStart, IncomingReservation, Replacement, Retirement, StatusDecision,
};
use crate::engine::frontend_events::FrontendEvents;
use crate::types::{CoreEvent, SessionStatus};
use iroh::SecretKey;
use std::sync::{Arc, Mutex as StdMutex};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// A connection worker looks its contact up before the directory turn that
/// publishes the session. Whatever ended the worker in between has to win.
#[tokio::test]
async fn a_session_whose_scope_was_cancelled_is_not_published() {
    let directory = spawn_directory(&CallSlot::default());
    let peer = SecretKey::generate().public();
    for ended in 0..3 {
        let scopes: [CancellationToken; 3] = Default::default();
        scopes[ended].cancel();
        assert!(matches!(
            directory.admit(peer, session(), true, scopes).await,
            Admission::Stopped
        ));
    }
    assert!(directory.session(&peer).await.is_none());
}

/// A pending outgoing call that waits for a replacement hears of one that arrives after
/// it looked, because it subscribed in the turn that found none.
#[tokio::test]
async fn a_replacement_that_arrives_after_the_look_wakes_the_waiting_call() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let amara = SecretKey::generate().public();
    let bjorn = SecretKey::generate().public();
    let calling = publish(&directory, amara).await;

    // A deferred candidate behind the calling session.
    let Some(Replacement::Wait(changes)) =
        directory.replacement_for(amara, calling.id, false).await
    else {
        panic!("nothing replaces the session yet");
    };
    assert!(!changes.has_changed().unwrap());
    let Admission::Deferred {
        candidate: lease, ..
    } = directory
        .admit(amara, session(), false, Default::default())
        .await
    else {
        panic!("a losing connection must wait behind the live session");
    };
    assert!(
        changes.has_changed().unwrap(),
        "the candidate must wake the call without another look"
    );
    assert!(matches!(
        directory.replacement_for(amara, calling.id, false).await,
        Some(Replacement::Candidate)
    ));
    // The look that leaves the call to the candidate makes it owe the call's end.
    assert!(matches!(
        directory.replacement_for(amara, calling.id, true).await,
        Some(Replacement::Candidate)
    ));
    drop(lease);
    let Retirement::WaitForCandidate(resolution) = directory
        .retire(amara, calling.id, None, notice())
        .await
        .unwrap()
    else {
        panic!("a candidate that owes the call's end stays until the session retires");
    };
    assert!(resolution.aborted_with_terminal());

    // A session that replaces the calling one outright.
    let calling = publish(&directory, bjorn).await;
    let Some(Replacement::Wait(changes)) = directory.replacement_for(bjorn, calling.id, true).await
    else {
        panic!("nothing replaces the session yet");
    };
    publish(&directory, bjorn).await;
    assert!(changes.has_changed().unwrap());
    assert!(matches!(
        directory.replacement_for(bjorn, calling.id, true).await,
        Some(Replacement::Replaced)
    ));

    // A closed directory has nothing to wait for.
    directory.close().await;
    assert!(
        directory
            .replacement_for(bjorn, calling.id, true)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn a_handle_answers_from_its_own_directory() {
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let [peer, stranger] = [(); 2].map(|()| SecretKey::generate().public());
    let replaced = publish(&directory, peer).await;
    let current = publish(&directory, peer).await;

    assert!(directory.is_current(peer, current.id).await);
    assert!(!directory.is_current(peer, replaced.id).await);
    assert!(directory.report_session_again(peer).await);
    assert!(!directory.report_session_again(stranger).await);
    directory.notify_members(vec![peer], 7).await;
    assert_eq!(current.take_room_reconcile_generation(), Some(7));

    directory.begin_outbound_attempt(peer).await;
    let latest = directory.begin_outbound_attempt(peer).await;
    assert_eq!(directory.outbound_generation(peer).await, latest);
    assert_eq!(directory.outbound_generation(stranger).await, 0);
    let _dial = directory.begin_dial(peer, 0).await;
    assert!(directory.dials().in_flight(peer) && !directory.dials().in_flight(stranger));

    let CallStart::Started(call) = start(&directory, peer).await else {
        panic!("the current session can place a call");
    };
    assert!(directory.may_place(peer, current.id, call).await);
    assert!(!directory.may_place(peer, replaced.id, call).await);
    directory
        .end_call_on_session_error(peer, current.id, notice())
        .await;
    assert_eq!(slot.current(), CallSlotState::Idle);

    let ringing = incoming(&directory, peer, current.id).await;
    directory.end_ringing(peer, replaced.id, ringing).await;
    assert_eq!(slot.current(), CallSlotState::PendingIncoming);
    directory.end_ringing(peer, current.id, ringing).await;
    assert_eq!(slot.current(), CallSlotState::Idle);

    // An offer the caller withdrew does not ask the user any more.
    directory.incoming_offers().receive(peer, OFFER + 1);
    directory.withdraw_incoming(peer, OFFER + 1);
    let offer = PromptOffer {
        offer_id: OFFER + 1,
        deadline: tokio::time::Instant::now() + crate::engine::HELLO_TIMEOUT,
    };
    let withdrawn = directory
        .reserve_incoming(peer, current.id, offer, None)
        .await;
    assert!(!matches!(
        withdrawn,
        IncomingReservation::Claimed(IncomingClaim::Prompting { .. })
    ));
    assert_eq!(slot.current(), CallSlotState::Idle);
}

#[tokio::test]
async fn a_status_is_told_exactly_when_the_directory_decides_so() {
    let told = Arc::new(StdMutex::new(Vec::new()));
    let events = {
        let told = Arc::clone(&told);
        FrontendEvents::new(Arc::new(move |event| {
            if let CoreEvent::Session { status, .. } = event {
                told.lock().unwrap().push(format!("{status:?}"));
            }
            Box::pin(async { Ok(()) })
        }))
    };
    let slot = CallSlot::default();
    let directory = spawn_directory(&slot);
    let peer = SecretKey::generate().public();
    let older = directory.begin_outbound_attempt(peer).await;
    let dial = directory.begin_outbound_attempt(peer).await;
    let connected = SessionStatus::Connected {
        relayed: false,
        remote_address: "203.0.113.7".into(),
    };
    let emit = |generation, status, wait| {
        directory.emit_outbound_status(peer, generation, status, events.clone(), wait)
    };

    let (decision, answered) = emit(dial, SessionStatus::Connecting, true).await;
    assert_eq!(decision, StatusDecision::Emit);
    answered
        .expect("the dial waits for the answer")
        .await
        .unwrap();
    let (decision, answered) = emit(older, SessionStatus::Inactive, true).await;
    assert_eq!(decision, StatusDecision::Stale);
    assert!(answered.is_none());

    let session = publish(&directory, peer).await;
    for id in [Uuid::new_v4(), session.id] {
        directory
            .report_connected(peer, id, connected.clone(), events.clone())
            .await;
    }
    let ended = directory.emit_inactive(peer, dial, events.clone()).await;
    assert_eq!(ended, StatusDecision::SuppressedActiveSession);
    directory
        .retire(peer, session.id, None, notice())
        .await
        .unwrap();
    let ended = directory.emit_inactive(peer, dial, events.clone()).await;
    assert_eq!(ended, StatusDecision::Emit);

    events.flush_invocations().await;
    let expected = [
        SessionStatus::Connecting,
        connected,
        SessionStatus::Inactive,
    ];
    assert_eq!(
        *told.lock().unwrap(),
        expected.map(|status| format!("{status:?}"))
    );
}
