use super::{PendingSessionCandidateRegistry, PendingSessionCandidateResolutionOutcome};
use iroh::SecretKey;
use uuid::Uuid;

#[tokio::test]
async fn pending_session_candidates_are_bounded_and_cancel_to_completion() {
    let registry = PendingSessionCandidateRegistry::default();
    let peer = SecretKey::generate().public();
    let predecessor_id = Uuid::new_v4();
    let first = registry.install(peer, predecessor_id);
    let first_resolution = registry
        .resolution_for(peer, predecessor_id)
        .expect("the predecessor should observe the first candidate");
    let second = registry.install(peer, predecessor_id);
    assert!(
        first.is_cancelled(),
        "the superseded candidate must be cancelled so its connection closes"
    );
    first_resolution.completed().await;
    let PendingSessionCandidateResolutionOutcome::Superseded(current) =
        registry.resolve_completed(peer, predecessor_id, first_resolution.id)
    else {
        panic!("predecessor waiters must follow the replacement candidate");
    };
    drop(first);
    assert_eq!(
        registry
            .resolution_for(peer, predecessor_id)
            .map(|resolution| resolution.id),
        Some(current.id),
        "dropping the superseded lease must keep the replacement registered"
    );
    let completion = registry
        .resolution_for(peer, predecessor_id)
        .expect("the predecessor should observe candidate completion");

    registry.cancel_all();
    assert!(
        second.is_cancelled(),
        "reset must cancel the retained candidate"
    );
    drop(second);
    completion.completed().await;

    assert!(
        !registry.install(peer, predecessor_id).is_cancelled(),
        "candidate ownership must be reusable after cancellation completes"
    );
}

#[tokio::test]
async fn canceled_pending_candidate_registry_entry_survives_lease_completion() {
    let registry = PendingSessionCandidateRegistry::default();
    let peer = SecretKey::generate().public();
    let predecessor_id = Uuid::new_v4();
    let lease = registry.install(peer, predecessor_id);
    let resolution = registry
        .resolution_for(peer, predecessor_id)
        .expect("the predecessor should observe candidate completion");

    registry.cancel_all();
    assert!(
        lease.is_cancelled(),
        "reset must cancel the retained candidate"
    );
    drop(lease);
    resolution.completed().await;

    assert!(
        registry.resolution_for(peer, predecessor_id).is_none(),
        "lease completion must remove the canceled candidate registry entry"
    );
}

#[tokio::test]
async fn terminal_resolution_survives_sequential_aborted_candidates() {
    let registry = PendingSessionCandidateRegistry::default();
    let peer = SecretKey::generate().public();
    let predecessor_id = Uuid::new_v4();
    let first = registry.install(peer, predecessor_id);
    let first_resolution = registry
        .claim_terminal_resolution(peer, predecessor_id)
        .expect("the predecessor should defer its terminal outcome");

    drop(first);
    first_resolution.completed().await;

    let second = registry.install(peer, predecessor_id);
    let second_resolution = registry
        .resolution_for(peer, predecessor_id)
        .expect("the replacement candidate should inherit predecessor resolution");
    let PendingSessionCandidateResolutionOutcome::Superseded(observed_second) =
        registry.resolve_completed(peer, predecessor_id, first_resolution.id)
    else {
        panic!("the stale first resolution must defer to the current candidate");
    };
    assert_eq!(observed_second.id, second_resolution.id);

    drop(second);
    second_resolution.completed().await;

    assert!(matches!(
        registry.resolve_completed(peer, predecessor_id, second_resolution.id),
        PendingSessionCandidateResolutionOutcome::Final {
            aborted_with_terminal: true
        }
    ));
}

/// A candidate that owes a call's end closes the peer's ringing call when it gives up.
#[test]
fn a_newer_candidate_owes_an_end_only_if_the_same_session_left_a_call_to_the_older() {
    let registry = PendingSessionCandidateRegistry::default();
    let peer = SecretKey::generate().public();
    let (predecessor, other) = (Uuid::new_v4(), Uuid::new_v4());
    let owes_an_end = |behind| {
        let newer = registry.install(peer, behind);
        let resolution = registry.resolution_for(peer, behind).unwrap();
        drop(newer);
        resolution.aborted_with_terminal()
    };

    let _older = registry.install(peer, predecessor);
    assert!(!owes_an_end(predecessor), "no call was left to the older");

    let _older = registry.install(peer, predecessor);
    registry
        .claim_terminal_resolution(peer, predecessor)
        .unwrap();
    assert!(!owes_an_end(other), "the call belongs to another session");
}

#[tokio::test]
async fn stale_aborted_resolution_waits_for_viable_successor() {
    let registry = PendingSessionCandidateRegistry::default();
    let peer = SecretKey::generate().public();
    let predecessor_id = Uuid::new_v4();
    let first = registry.install(peer, predecessor_id);
    let first_resolution = registry
        .claim_terminal_resolution(peer, predecessor_id)
        .expect("the predecessor should defer its terminal outcome");

    drop(first);
    first_resolution.completed().await;

    let second = registry.install(peer, predecessor_id);
    let second_resolution = registry
        .resolution_for(peer, predecessor_id)
        .expect("the predecessor should observe the viable successor");
    let PendingSessionCandidateResolutionOutcome::Superseded(observed_second) =
        registry.resolve_completed(peer, predecessor_id, first_resolution.id)
    else {
        panic!("stale completion must not resolve while a successor remains viable");
    };
    assert_eq!(observed_second.id, second_resolution.id);

    registry.promote(peer, second.id());
    observed_second.completed().await;

    assert!(matches!(
        registry.resolve_completed(peer, predecessor_id, observed_second.id),
        PendingSessionCandidateResolutionOutcome::Final {
            aborted_with_terminal: false
        }
    ));
}

#[tokio::test]
async fn promoted_candidate_does_not_inherit_abort_outcome() {
    let registry = PendingSessionCandidateRegistry::default();
    let peer = SecretKey::generate().public();
    let predecessor_id = Uuid::new_v4();
    let candidate = registry.install(peer, predecessor_id);
    let resolution = registry
        .claim_terminal_resolution(peer, predecessor_id)
        .expect("the predecessor should defer its terminal outcome");

    registry.promote(peer, candidate.id());
    resolution.completed().await;

    assert!(
        !resolution.aborted_with_terminal(),
        "promotion must preserve the pending call instead of terminalizing it"
    );
    assert!(
        registry.resolution_for(peer, predecessor_id).is_none(),
        "promotion must remove the resolved candidate"
    );
}
