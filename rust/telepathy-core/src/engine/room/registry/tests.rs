use super::*;
use crate::engine::call::slot::CallSlotState;
use crate::engine::error::ErrorKind;
use crate::engine::frontend_events::FrontendEvents;
use crate::engine::session::messages::AudioHeader;
use futures_util::FutureExt;
use iroh::SecretKey;
use std::pin::pin;
use std::task::{Context, Waker};
use tokio::sync::mpsc;

fn members() -> [PublicKey; 2] {
    [
        SecretKey::generate().public(),
        SecretKey::generate().public(),
    ]
}

fn capture_plan() -> Arc<CapturePlan> {
    Arc::new(CapturePlan::new(
        None,
        None,
        0,
        AudioHeader {
            sample_rate: 48_000,
            codec_enabled: true,
            vbr: true,
            residual_bits: 4.0,
        },
    ))
}

#[tokio::test]
async fn only_authorized_members_can_wait_for_the_exact_pending_hash() {
    let slot = CallSlot::default();
    let rooms = RoomRegistry::new(&slot);
    let peers = members();
    let outsider = SecretKey::generate().public();
    let operation = CancellationToken::new();
    let join = rooms.begin_join(&peers, &operation).unwrap();
    let identity = join.identity();
    assert_eq!(identity.hash, room_hash(&HashSet::from(peers)));
    assert_eq!(slot.snapshot().id(), join.owner());
    assert_eq!(rooms.pending_identity(&peers[0]).unwrap(), Some(identity));
    assert!(rooms.admits(&peers[1]).await.unwrap());
    assert!(!rooms.admits(&outsider).await.unwrap());
    assert!(
        rooms
            .await_handshake(&operation, &outsider, identity)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        rooms
            .await_handshake(
                &operation,
                &peers[0],
                RoomIdentity {
                    hash: identity.hash ^ 1,
                    ..identity
                }
            )
            .await
            .unwrap()
            .is_none()
    );

    assert!(
        matches!(rooms.begin_join(&[outsider], &operation), Err(e) if matches!(e.kind,ErrorKind::CallAlreadyActive))
    );
    assert_eq!(rooms.pending_identity(&peers[1]).unwrap(), Some(identity));
    assert_eq!(rooms.current_generation().await, None);
    let cancel = join.cancellation();
    let owner = join.owner();
    drop(join);
    assert!(cancel.is_cancelled());
    assert!(!operation.is_cancelled());
    assert!(!rooms.cancel_if_match(owner));
    assert!(!rooms.admits(&peers[1]).await.unwrap());
    assert_eq!(slot.current(), CallSlotState::Idle);
}

/// Released apps compute these.
#[test]
fn the_hash_of_a_room_stays_what_other_versions_compute() {
    let member = |seed| SecretKey::from_bytes(&[seed; 32]).public();
    let hash_of = |seeds: &[u8]| room_hash(&seeds.iter().copied().map(member).collect());
    assert_eq!(hash_of(&[]), 0);
    assert_eq!(hash_of(&[1]), 0xfa2a_3642_cc9d_f5df);
    assert_eq!(hash_of(&[1, 2]), 0xf6f6_3a73_ae55_70c1);
    assert_eq!(hash_of(&[1, 2, 3]), 0xeec9_f0c6_c337_4e2e);
}

/// The other members compute the hash from their own copy of the list.
#[test]
fn a_member_listed_twice_does_not_change_the_room() {
    let rooms = RoomRegistry::new(&CallSlot::default());
    let [amara, bjorn] = members();
    let operation = CancellationToken::new();
    let hash_of = |list: &[PublicKey]| rooms.begin_join(list, &operation).unwrap().identity().hash;

    let once = hash_of(&[amara, bjorn]);

    assert_eq!(hash_of(&[amara, bjorn, bjorn]), once);
    assert_eq!(hash_of(&[bjorn, amara, bjorn, bjorn]), once);
    assert_ne!(hash_of(&[amara]), once);
}

#[tokio::test]
async fn a_leg_that_negotiates_before_publication_gets_the_rooms_own_plan() {
    let rooms = RoomRegistry::new(&CallSlot::default());
    let peers = members();
    let operation = CancellationToken::new();
    let mut cx = Context::from_waker(Waker::noop());

    let abandoned = rooms.begin_join(&peers, &operation).unwrap();
    let identity = abandoned.identity();
    let mut leg = pin!(rooms.await_capture_plan(&operation, &peers[0], identity));
    assert!(leg.as_mut().poll(&mut cx).is_pending());
    drop(abandoned);
    assert!(
        leg.await.unwrap().is_none(),
        "the join ended without a plan"
    );

    let mut join = rooms.begin_join(&peers, &operation).unwrap();
    let identity = join.identity();
    let mut leg = pin!(rooms.await_capture_plan(&operation, &peers[0], identity));
    assert!(leg.as_mut().poll(&mut cx).is_pending());
    let plan = capture_plan();
    join.announce_capture(&plan);
    assert!(Arc::ptr_eq(&leg.await.unwrap().unwrap(), &plan));

    join.controller_spawned();
    let (sender, _receiver) = mpsc::channel(32);
    join.publish(
        sender,
        CancellationToken::new(),
        Arc::new(Notify::new()),
        plan.clone(),
    )
    .await
    .unwrap()
    .stop_previous();
    let published = rooms.await_capture_plan(&operation, &peers[1], identity);
    assert!(Arc::ptr_eq(&published.await.unwrap().unwrap(), &plan));
    let stale = RoomIdentity {
        generation: identity.generation - 1,
        ..identity
    };
    let stale = rooms.await_capture_plan(&operation, &peers[1], stale);
    assert!(stale.await.unwrap().is_none());
}

/// Two members never dial each other, so the one with the lower key has to.
#[tokio::test]
async fn a_member_dials_the_members_with_higher_keys_while_the_room_is_live() {
    let slot = CallSlot::default();
    let rooms = RoomRegistry::new(&slot);
    let mut peers = [(); 4].map(|()| SecretKey::generate().public());
    peers.sort_unstable();
    let [lowest, me, higher, highest] = peers;
    let operation = CancellationToken::new();
    let mut join = rooms.begin_join(&peers, &operation).unwrap();
    let (owner, generation) = (join.owner(), join.identity().generation);
    assert!(rooms.dial_targets(&me).await.is_none(), "not published yet");
    let (sender, _receiver) = mpsc::channel(32);
    join.controller_spawned();
    join.publish(
        sender,
        CancellationToken::new(),
        Arc::new(Notify::new()),
        capture_plan(),
    )
    .await
    .unwrap()
    .stop_previous();
    assert_eq!(rooms.current_generation().await, Some(generation));
    assert!(
        rooms.reconcile_requested().now_or_never().is_some(),
        "the manager is told to dial"
    );

    for (local, targets) in [
        (me, vec![higher, highest]),
        (lowest, vec![me, higher, highest]),
        (highest, vec![]),
    ] {
        let targets = targets.into_iter().collect();
        assert_eq!(
            rooms.dial_targets(&local).await,
            Some((generation, targets))
        );
    }

    // Its sessions are still a member's until the controller has cleaned up.
    assert!(rooms.end_call(owner).await);
    assert!(rooms.contains(&higher).await);
    assert!(!rooms.contains(&SecretKey::generate().public()).await);
    assert!(rooms.reconcile_requested().now_or_never().is_none());
    rooms.finish(generation, owner, None).await;
    assert!(!rooms.contains(&higher).await);
    assert!(
        rooms.reconcile_requested().now_or_never().is_some(),
        "the manager is told to stop dialing"
    );
}

#[tokio::test]
async fn a_leg_that_is_not_the_pending_rooms_does_not_wait_for_its_plan() {
    let rooms = RoomRegistry::new(&CallSlot::default());
    let peers = members();
    let operation = CancellationToken::new();
    let join = rooms.begin_join(&peers, &operation).unwrap();
    let identity = join.identity();
    let earlier = RoomIdentity {
        generation: identity.generation - 1,
        ..identity
    };
    let outsider = SecretKey::generate().public();
    for (peer, expected) in [(outsider, identity), (peers[0], earlier)] {
        let plan = rooms.await_capture_plan(&operation, &peer, expected);
        assert!(matches!(plan.now_or_never(), Some(Ok(None))));
    }
}

#[tokio::test]
async fn a_join_that_was_cancelled_or_lost_the_slot_is_never_published() {
    let slot = CallSlot::default();
    let rooms = RoomRegistry::new(&slot);
    let peers = members();
    let operation = CancellationToken::new();
    // Publication picks at random between a free lock and the cancellation.
    for round in 0..40 {
        let mut join = rooms.begin_join(&peers, &operation).unwrap();
        let owner = join.owner();
        join.controller_spawned();
        if round % 2 == 0 {
            join.cancellation().cancel();
        } else {
            assert!(slot.end(owner, None));
        }
        let (sender, _receiver) = mpsc::channel(32);

        let published = join.publish(
            sender,
            CancellationToken::new(),
            Arc::new(Notify::new()),
            capture_plan(),
        );

        assert!(published.await.is_none());
        assert_eq!(rooms.current_generation().await, None);
        assert!(!rooms.admits(&peers[0]).await.unwrap());
        slot.end(owner, None);
    }
}

// A manager teardown can run between shutdown cancelling the manager
// and sweeping unpublished joins. The sweep must still find the join.
#[tokio::test]
async fn unpublished_join_stays_cancellable_after_manager_teardown_takes_admission() {
    let slot = CallSlot::default();
    let rooms = RoomRegistry::new(&slot);
    let peers = members();
    let operation = CancellationToken::new();
    let join = rooms.begin_join(&peers, &operation).unwrap();
    let first = join.owner();
    let (identity, completion) = rooms.pending_for(&peers[0]).unwrap().unwrap();
    let mut waiter = pin!(rooms.await_handshake(&operation, &peers[0], identity));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(waiter.as_mut().poll(&mut cx).is_pending());
    rooms.revoke_admission();
    assert!(completion.is_cancelled());
    assert!(matches!(
        waiter.as_mut().poll(&mut cx),
        std::task::Poll::Ready(Ok(None))
    ));
    assert!(!rooms.admits(&peers[0]).await.unwrap());
    assert!(!join.cancellation().is_cancelled());
    rooms.cancel_unpublished();
    assert!(join.cancellation().is_cancelled());
    drop(join);

    let retry = rooms.begin_join(&peers, &operation).unwrap();
    rooms.revoke_admission();
    assert!(!rooms.end_call(first).await);
    assert!(!retry.cancellation().is_cancelled());
    assert!(rooms.end_call(retry.owner()).await);
    assert!(retry.cancellation().is_cancelled());
}

#[tokio::test]
async fn a_room_the_user_hung_up_on_is_not_offered_before_its_controller_hears_of_it() {
    let slot = CallSlot::default();
    let rooms = RoomRegistry::new(&slot);
    let peers = members();
    let operation = CancellationToken::new();
    let mut join = rooms.begin_join(&peers, &operation).unwrap();
    let owner = join.owner();
    let identity = join.identity();
    let (sender, _receiver) = mpsc::channel(32);
    let end_call = Arc::new(Notify::new());
    join.controller_spawned();
    join.publish(
        sender,
        CancellationToken::new(),
        end_call.clone(),
        capture_plan(),
    )
    .await
    .unwrap()
    .stop_previous();
    assert_eq!(rooms.active_for(&peers[1]).await, Some(identity));

    assert!(rooms.end_call(owner).await);

    assert_eq!(rooms.active_for(&peers[1]).await, None);
    assert_eq!(rooms.incoming_for(&peers[1]).await.unwrap(), None);
    assert!(rooms.dial_targets(&peers[0]).await.is_none());
    assert!(
        end_call.notified().now_or_never().is_some(),
        "the controller is told to end the room"
    );
}

#[tokio::test]
async fn handshake_rechecks_active_membership_after_revocation_and_publication() {
    let slot = CallSlot::default();
    let rooms = RoomRegistry::new(&slot);
    let peers = members();
    let operation = CancellationToken::new();
    let mut join = rooms.begin_join(&peers, &operation).unwrap();
    let owner = join.owner();
    let join_cancel = join.cancellation();
    let identity = join.identity();
    let mut waiter = pin!(rooms.await_handshake(&operation, &peers[0], identity));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(waiter.as_mut().poll(&mut cx).is_pending());
    rooms.revoke_admission();
    let (sender, _receiver) = mpsc::channel(32);
    let generation = identity.generation;
    let cancel = CancellationToken::new();
    let end_call = Arc::new(Notify::new());
    join.controller_spawned();
    join.publish(
        sender.clone(),
        cancel.clone(),
        end_call.clone(),
        capture_plan(),
    )
    .await
    .unwrap()
    .stop_previous();
    let std::task::Poll::Ready(Ok(Some((active, stop)))) = waiter.as_mut().poll(&mut cx) else {
        panic!("waiting handshake must find the published room");
    };
    assert!(sender.same_channel(&active));
    rooms.cancel_unpublished();
    assert!(!rooms.cancel_if_match(owner));
    assert!(!join_cancel.is_cancelled());
    rooms.clear_generation(generation.wrapping_sub(1)).await;
    assert_eq!(rooms.active_for(&peers[0]).await, Some(identity));
    assert!(rooms.end_call(owner).await);
    assert!(pin!(end_call.notified()).as_mut().poll(&mut cx).is_ready());
    rooms.reset_active().await;
    assert!(stop.is_cancelled());
    assert!(
        !rooms.clear_generation(generation).await,
        "the user had hung up before the manager stopped"
    );
    assert_eq!(rooms.current_generation().await, None);
}

/// A member is admitted from the start of a join, across its publication, until the
/// room ends. Someone outside the room never is.
#[tokio::test]
async fn a_member_stays_admitted_from_the_join_until_the_room_ends() {
    let slot = CallSlot::default();
    let rooms = RoomRegistry::new(&slot);
    let peers = members();
    let outsider = SecretKey::generate().public();
    let mut cx = Context::from_waker(Waker::noop());
    assert!(
        pin!(rooms.no_longer_admits(&peers[0]))
            .poll(&mut cx)
            .is_ready(),
        "no room admits anyone before a join"
    );

    let operation = CancellationToken::new();
    let mut join = rooms.begin_join(&peers, &operation).unwrap();
    let mut member = pin!(rooms.no_longer_admits(&peers[0]));
    assert!(member.as_mut().poll(&mut cx).is_pending());
    assert!(
        pin!(rooms.no_longer_admits(&outsider))
            .poll(&mut cx)
            .is_ready()
    );

    let (sender, _receiver) = mpsc::channel(32);
    let cancel = CancellationToken::new();
    join.controller_spawned();
    join.publish(
        sender,
        cancel.clone(),
        Arc::new(Notify::new()),
        capture_plan(),
    )
    .await
    .unwrap()
    .stop_previous();
    assert!(
        member.as_mut().poll(&mut cx).is_pending(),
        "publication keeps the member admitted"
    );

    cancel.cancel();
    assert!(member.as_mut().poll(&mut cx).is_ready());
}

#[tokio::test]
async fn an_abandoned_join_stops_admitting_its_members() {
    let slot = CallSlot::default();
    let rooms = RoomRegistry::new(&slot);
    let peers = members();
    let operation = CancellationToken::new();
    let mut cx = Context::from_waker(Waker::noop());

    let join = rooms.begin_join(&peers, &operation).unwrap();
    let mut dropped = pin!(rooms.no_longer_admits(&peers[1]));
    assert!(dropped.as_mut().poll(&mut cx).is_pending());
    drop(join);
    assert!(dropped.as_mut().poll(&mut cx).is_ready());

    let _join = rooms.begin_join(&peers, &operation).unwrap();
    let mut revoked = pin!(rooms.no_longer_admits(&peers[1]));
    assert!(revoked.as_mut().poll(&mut cx).is_pending());
    rooms.revoke_admission();
    assert!(revoked.as_mut().poll(&mut cx).is_ready());
}

#[tokio::test]
async fn same_members_rejoin_rejects_old_handshake_leave_and_cleanup() {
    let slot = CallSlot::default();
    let rooms = RoomRegistry::new(&slot);
    let peers = members();
    let operation = CancellationToken::new();
    let mut first = rooms.begin_join(&peers, &operation).unwrap();
    let original = rooms.incoming_for(&peers[0]).await.unwrap().unwrap();
    let first_owner = first.owner();
    let mut stalled = pin!(rooms.await_handshake(&operation, &peers[0], original));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(stalled.as_mut().poll(&mut cx).is_pending());

    let (sender, receiver) = mpsc::channel(32);
    first.controller_spawned();
    first
        .publish(
            sender,
            CancellationToken::new(),
            Arc::new(Notify::new()),
            capture_plan(),
        )
        .await
        .unwrap()
        .stop_previous();
    let (old_sender, stop) = rooms
        .await_handshake(&operation, &peers[1], original)
        .await
        .unwrap()
        .unwrap();
    drop(receiver);
    stop.cancel();
    rooms.finish(original.generation, first_owner, None).await;

    let mut retry = rooms.begin_join(&peers, &operation).unwrap();
    let current = retry.identity();
    let owner = retry.owner();
    assert_eq!(original.hash, current.hash);
    assert!(current.generation > original.generation);
    let (sender, mut receiver) = mpsc::channel(32);
    retry.controller_spawned();
    retry
        .publish(
            sender,
            CancellationToken::new(),
            Arc::new(Notify::new()),
            capture_plan(),
        )
        .await
        .unwrap()
        .stop_previous();

    // Resume the old negotiation only after the replacement is visible.
    assert!(stalled.await.unwrap().is_none());
    assert!(
        old_sender
            .send(RoomMessage::Leave {
                peer: peers[1],
                connection_id: 17
            })
            .await
            .is_err()
    );
    assert!(matches!(
        receiver.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    rooms.finish(original.generation, first_owner, None).await;
    assert_eq!(slot.snapshot().id(), owner);
    assert_eq!(rooms.active_for(&peers[0]).await, Some(current));
    assert!(!rooms.is_current_dial(&peers[0], original.generation).await);
    assert!(rooms.is_current_dial(&peers[0], current.generation).await);
    rooms.finish(current.generation, owner, None).await;
    assert_eq!(slot.current(), CallSlotState::Idle);
}

#[test]
fn late_drop_after_controller_setup_failure_preserves_replacement_admission() {
    let slot = CallSlot::default();
    let rooms = RoomRegistry::new(&slot);
    let peers = members();
    let operation = CancellationToken::new();
    let mut first = rooms.begin_join(&peers, &operation).unwrap();
    first.controller_spawned();
    let (_, first_completion) = rooms.pending_for(&peers[0]).unwrap().unwrap();

    // A failed controller can release the slot before the caller observes
    // the closed ready channel and drops its guard.
    assert!(slot.end(first.owner(), None));
    let retry = rooms.begin_join(&peers, &operation).unwrap();
    let (_, retry_completion) = rooms.pending_for(&peers[0]).unwrap().unwrap();
    assert!(first_completion.is_cancelled());
    drop(first);
    assert_eq!(slot.snapshot().id(), retry.owner());
    assert_eq!(
        rooms.pending_identity(&peers[0]).unwrap(),
        Some(retry.identity())
    );
    assert!(!retry_completion.is_cancelled());
    assert!(!retry.cancellation().is_cancelled());
    rooms.cancel_unpublished();
    assert!(retry.cancellation().is_cancelled());
}

#[tokio::test]
async fn dropped_join_after_handoff_leaves_release_to_its_controller() {
    let slot = CallSlot::default();
    let rooms = RoomRegistry::new(&slot);
    let peers = members();
    let operation = CancellationToken::new();
    let mut join = rooms.begin_join(&peers, &operation).unwrap();
    let owner = join.owner();
    let cancel = join.cancellation();
    join.controller_spawned();
    drop(join);
    assert!(cancel.is_cancelled());
    assert_eq!(slot.snapshot().id(), owner);
    assert!(!rooms.admits(&peers[0]).await.unwrap());
    assert!(slot.end(owner, None));
    let retry = rooms.begin_join(&peers, &operation).unwrap();
    assert_ne!(owner, retry.owner());
    assert!(!rooms.cancel_if_match(owner));
    assert!(!retry.cancellation().is_cancelled());
}
/// The drain of a manager lifetime and the shutdown both end the room, and its
/// controller can take long to clean up.
#[tokio::test]
async fn a_room_reports_its_end_once_unless_the_user_hung_up_first() {
    const HANG_UP: bool = true;
    const MANAGER: bool = false;
    for (order, reports) in [
        (&[MANAGER][..], 1),
        (&[MANAGER, MANAGER], 1),
        (&[MANAGER, MANAGER, MANAGER], 1),
        (&[MANAGER, HANG_UP, MANAGER], 1),
        (&[HANG_UP], 0),
        (&[HANG_UP, MANAGER, MANAGER], 0),
    ] {
        let (events, mut heard) = FrontendEvents::recorded();
        let slot = CallSlot::new(events);
        let rooms = RoomRegistry::new(&slot);
        let peers = members();
        let mut join = rooms.begin_join(&peers, &CancellationToken::new()).unwrap();
        let (owner, generation) = (join.owner(), join.identity().generation);
        join.controller_spawned();
        let (sender, _receiver) = mpsc::channel(32);
        join.publish(
            sender,
            CancellationToken::new(),
            Arc::new(Notify::new()),
            capture_plan(),
        )
        .await
        .unwrap()
        .stop_previous();

        for hang_up in order {
            if *hang_up {
                assert!(rooms.end_call(owner).await);
            } else {
                rooms.reset_active().await;
            }
        }
        assert!(heard.call_states().is_empty(), "the room is not over yet");
        rooms.finish(generation, owner, None).await;
        rooms.reset_active().await;

        assert_eq!(heard.call_states().len(), reports, "{order:?}");
        assert_eq!(slot.current(), CallSlotState::Idle);
    }
}
