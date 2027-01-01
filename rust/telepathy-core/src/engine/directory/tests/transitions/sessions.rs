use super::{defer, directory, publish};
use crate::engine::directory::{SessionRelation, StatusDecision};
use iroh::SecretKey;
use std::sync::Arc;

/// Only the peer's current, running session reports where its connection runs, and
/// none does once the directory drained.
#[test]
fn only_the_current_running_session_reports_its_connection() {
    let (mut directory, _slot) = directory();
    let amara = SecretKey::generate().public();
    let bjorn = SecretKey::generate().public();
    let replaced = publish(&mut directory, amara);
    let current = publish(&mut directory, amara);
    let other = publish(&mut directory, bjorn);

    assert!(directory.reports_status(amara, current.id));
    assert!(
        !directory.reports_status(amara, replaced.id),
        "a replaced session no longer speaks for the peer"
    );
    assert!(
        !directory.reports_status(bjorn, current.id),
        "a session speaks for its own peer only"
    );
    assert!(
        !directory.reports_status(SecretKey::generate().public(), current.id),
        "a peer without a session has nothing to report"
    );

    // A finished session only delivers its last messages.
    current.mark_finished();
    assert!(!directory.reports_status(amara, current.id));

    // Told once, a path is not told again until the frontend may show something else
    // for the peer: another status, or another session that then gave way.
    assert!(other.status_unreported());
    assert!(directory.take_status_report(bjorn, other.id));
    assert!(!other.status_unreported());
    directory.status_told(bjorn);
    assert!(other.status_unreported());
    assert!(directory.take_status_report(bjorn, other.id));
    // A request to connect to a contact that is already connected gets its answer.
    assert!(directory.report_session_again(bjorn));
    assert!(other.status_unreported());
    assert!(directory.take_status_report(bjorn, other.id));
    assert!(!directory.report_session_again(SecretKey::generate().public()));
    let restored = Arc::clone(&other);
    publish(&mut directory, bjorn);
    assert!(
        !restored.status_unreported(),
        "a replaced session has nothing to tell"
    );
    assert!(directory.restore_room_predecessor(
        bjorn,
        directory.session(&bjorn).unwrap().id,
        &restored
    ));
    assert!(restored.status_unreported());

    assert!(directory.reports_status(bjorn, other.id));
    directory.drain();
    assert!(
        !directory.reports_status(bjorn, other.id),
        "nothing reports after the drain"
    );
}

/// An older dial may still report after a newer one began, and a session may end after
/// its peer was dialed again.
#[test]
fn only_the_latest_dial_speaks_for_a_peer_without_a_session() {
    let (mut directory, _slot) = directory();
    let [peer, other] = [(); 2].map(|()| SecretKey::generate().public());
    assert_eq!(directory.outbound_generation(peer), 0);
    assert_eq!(directory.inactive_status(peer, 0), StatusDecision::Emit);
    let older = directory.begin_outbound_attempt(peer);
    let newer = directory.begin_outbound_attempt(peer);
    assert_eq!(directory.outbound_generation(peer), newer);
    assert_eq!(directory.outbound_generation(other), 0);

    for inactive in [false, true] {
        let status = |generation| directory.outbound_status(peer, generation, inactive);
        assert_eq!(status(older), StatusDecision::Stale);
        assert_eq!(status(newer), StatusDecision::Emit);
    }
    assert_eq!(
        directory.inactive_status(peer, older),
        StatusDecision::Stale
    );
    assert_eq!(directory.inactive_status(peer, newer), StatusDecision::Emit);

    publish(&mut directory, peer);
    assert_eq!(
        directory.outbound_status(peer, newer, false),
        StatusDecision::Emit
    );
    for decision in [
        directory.outbound_status(peer, newer, true),
        directory.inactive_status(peer, newer),
    ] {
        assert_eq!(decision, StatusDecision::SuppressedActiveSession);
    }

    directory.drain();
    assert_eq!(
        directory.outbound_status(peer, newer, false),
        StatusDecision::Stale
    );
}

#[test]
fn candidate_promotes_only_behind_its_current_predecessor() {
    let (mut directory, _slot) = directory();
    let peer = SecretKey::generate().public();
    let predecessor = publish(&mut directory, peer);
    let (superseded, superseded_lease) = defer(&mut directory, peer);
    let (candidate, lease) = defer(&mut directory, peer);
    assert!(
        !directory.promote(peer, &superseded, predecessor.id, superseded_lease.id()),
        "a newer connection supersedes the parked candidate"
    );
    assert!(directory.promote(peer, &candidate, predecessor.id, lease.id()));
    assert_eq!(
        directory.relation(peer, candidate.id),
        SessionRelation::Current
    );

    let (late, late_lease) = defer(&mut directory, peer);
    let third = publish(&mut directory, peer);
    assert!(
        !directory.promote(peer, &late, candidate.id, late_lease.id()),
        "a third winner replaced the predecessor"
    );
    assert_eq!(directory.relation(peer, third.id), SessionRelation::Current);
}

#[test]
fn room_predecessor_is_restored_only_while_its_replacement_is_current() {
    let (mut directory, _slot) = directory();
    let peer = SecretKey::generate().public();
    let predecessor = publish(&mut directory, peer);
    let replacement = publish(&mut directory, peer);
    assert!(directory.restore_room_predecessor(peer, replacement.id, &predecessor));
    assert_eq!(
        directory.relation(peer, predecessor.id),
        SessionRelation::Current
    );

    let replacement = publish(&mut directory, peer);
    let third = publish(&mut directory, peer);
    assert!(!directory.restore_room_predecessor(peer, replacement.id, &predecessor));
    assert_eq!(directory.relation(peer, third.id), SessionRelation::Current);

    let replacement = publish(&mut directory, peer);
    let finished = third;
    finished.mark_finished();
    assert!(!directory.restore_room_predecessor(peer, replacement.id, &finished));
}

#[test]
fn a_joined_room_is_offered_on_the_sessions_of_its_members_only() {
    let (mut directory, _slot) = directory();
    let [member, outsider, absent] = [(); 3].map(|()| SecretKey::generate().public());
    let session = publish(&mut directory, member);
    let other = publish(&mut directory, outsider);

    directory.notify_members(&[absent, member], 7);

    assert_eq!(session.take_room_reconcile_generation(), Some(7));
    assert_eq!(other.take_room_reconcile_generation(), None);
    let mut peers: Vec<_> = directory.sessions().iter().map(|(peer, _)| *peer).collect();
    peers.sort_unstable();
    let mut expected = [member, outsider];
    expected.sort_unstable();
    assert_eq!(peers, expected);
}
