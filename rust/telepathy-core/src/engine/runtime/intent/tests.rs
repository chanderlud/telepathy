use super::RuntimeIntent;
use crate::engine::call::slot::{CallSlot, CallSlotLease, CallSlotState, Exclusive};
use crate::engine::error::ErrorKind;
use crate::types::Contact;
use futures_util::FutureExt;
use iroh::SecretKey;
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
async fn refused_switch_before_first_start_preserves_desired_runtime() {
    let runtime = Arc::new(RuntimeIntent::default());
    let slot = CallSlot::default();
    let origin = SecretKey::generate();
    let saved_contact = Contact::new(
        "Rosa Park".into(),
        SecretKey::generate().public().to_string(),
    )
    .unwrap();
    let revision = runtime.replace_desired_runtime_infallible(
        origin.clone(),
        vec![saved_contact.clone()],
        Vec::new(),
    );
    let new_contact = Contact::new(
        "Marisol Díaz".into(),
        SecretKey::generate().public().to_string(),
    )
    .unwrap();
    let prepared = runtime
        .prepare_switch(&slot, SecretKey::generate(), vec![new_contact], Vec::new())
        .await
        .unwrap();

    let outcome = tokio::time::timeout(Duration::from_secs(2), prepared.commit()).await;
    let desired = runtime.desired_runtime().unwrap();
    assert_eq!(
        desired.revision, revision,
        "BUG facade-2: commit advanced the desired revision before refusing"
    );
    let peers: Vec<_> = desired.dial_targets().collect();
    assert_eq!(peers, [saved_contact.peer_id]);
    assert_eq!(desired.identity.unwrap().public(), origin.public());
    assert!(matches!(
        outcome.expect("commit must return promptly"),
        Err(error) if matches!(error.kind, ErrorKind::RuntimeNotReady)
    ));
}

#[test]
fn dropped_lease_releases_only_its_exact_slot_generation() {
    let slot = CallSlot::default();
    let lease = CallSlotLease::acquire(&slot, Exclusive::IdentitySwitch).unwrap();
    let stale_owner = lease.id();
    drop(lease);
    assert!(
        slot.acquire(Exclusive::AudioTest).is_some(),
        "a new owner takes the released slot"
    );
    assert!(!slot.end(stale_owner, None));
    assert_eq!(slot.current(), CallSlotState::AudioTest);
}

#[tokio::test]
async fn readiness_rejects_stale_revisions_and_queues_from_same_revision_retries() {
    let state = Arc::new(RuntimeIntent::new(&Default::default()));
    let directory = || {
        crate::engine::directory::DirectoryHandle::new(CallSlot::default(), Default::default()).0
    };
    let first =
        state.replace_desired_runtime_infallible(SecretKey::generate(), Vec::new(), Vec::new());
    let (old, _old_receiver) = tokio::sync::mpsc::channel(8);
    assert!(
        state
            .mark_runtime_applied(first, old.clone(), directory())
            .unwrap()
    );
    let captured = state.wait_for_runtime_applied(first).await.unwrap();
    assert!(captured.queue.same_channel(&old));

    // A prepared switch can keep the gate busy through a worker failure
    // and retry. Even an open sender from the retired iteration is stale.
    let gate = state.identity_session_gate.lock().await;
    let contact = crate::types::Contact::new(
        "Rosa Park".into(),
        SecretKey::generate().public().to_string(),
    )
    .unwrap();
    let mut start = std::pin::pin!(state.record_start(&contact));
    tokio::select! {
        biased;
        _ = &mut start => panic!("a prepared switch must exclude contact registration"),
        _ = std::future::ready(()) => {}
    }
    state.withdraw();
    assert!(
        state
            .wait_for_runtime_applied(first)
            .now_or_never()
            .is_none(),
        "a retired iteration is not ready any more"
    );
    let (retry, _receiver) = tokio::sync::mpsc::channel(8);
    assert!(
        state
            .mark_runtime_applied(first, retry.clone(), directory())
            .unwrap()
    );
    drop(gate);
    assert!(matches!(
        start.await.err().expect("a stale start must fail").kind,
        super::ErrorKind::RuntimeNotReady
    ));
    assert!(state.desired_runtime().unwrap().contacts.is_empty());

    // A start recorded against the retry still cannot use the retired queue.
    let recorded = state.record_start(&contact).await.unwrap();
    let mut submissions = 0;
    let stale = state.submit_if_current(
        first,
        contact.peer_id,
        &recorded.peer_token,
        &captured.queue,
        || submissions += 1,
    );
    assert!(matches!(
        stale.unwrap_err().kind,
        super::ErrorKind::RuntimeNotReady
    ));
    state
        .submit_if_current(first, contact.peer_id, &recorded.peer_token, &retry, || {
            submissions += 1
        })
        .unwrap();
    assert_eq!(submissions, 1);

    let next =
        state.replace_desired_runtime_infallible(SecretKey::generate(), Vec::new(), Vec::new());
    assert_ne!(first, next);
    assert!(!state.mark_runtime_applied(first, old, directory()).unwrap());
    let stale = state
        .wait_for_runtime_applied(first)
        .await
        .err()
        .expect("stale readiness must fail");
    assert!(matches!(stale.kind, super::ErrorKind::RuntimeSuperseded));
    let (current, _receiver) = tokio::sync::mpsc::channel(8);
    assert!(
        state
            .mark_runtime_applied(next, current.clone(), directory())
            .unwrap()
    );
    assert!(
        state
            .wait_for_runtime_applied(next)
            .await
            .unwrap()
            .queue
            .same_channel(&current)
    );
}

#[tokio::test]
async fn retiring_a_contact_supersedes_only_its_own_recorded_start() {
    let state = Arc::new(RuntimeIntent::default());
    let directory = || {
        crate::engine::directory::DirectoryHandle::new(CallSlot::default(), Default::default()).0
    };
    let revision =
        state.replace_desired_runtime_infallible(SecretKey::generate(), Vec::new(), Vec::new());
    let contact = |name: &str| {
        crate::types::Contact::new(name.to_owned(), SecretKey::generate().public().to_string())
            .unwrap()
    };
    let (removed, kept) = (contact("Søren Kierkegaard"), contact("Ada Lovelace"));
    let (queue, _receiver) = tokio::sync::mpsc::channel(8);
    assert!(
        state
            .mark_runtime_applied(revision, queue.clone(), directory())
            .unwrap()
    );
    let removed_start = state.record_start(&removed).await.unwrap();
    let kept_start = state.record_start(&kept).await.unwrap();
    let removed_scope = state.peer_scope(removed.peer_id);
    let kept_scope = state.peer_scope(kept.peer_id);

    state.retire_contact(removed.peer_id);

    let mut submissions = 0;
    let superseded = state.submit_if_current(
        removed_start.revision,
        removed.peer_id,
        &removed_start.peer_token,
        &queue,
        || submissions += 1,
    );
    assert!(matches!(
        superseded.unwrap_err().kind,
        super::ErrorKind::RuntimeSuperseded
    ));
    state
        .submit_if_current(
            kept_start.revision,
            kept.peer_id,
            &kept_start.peer_token,
            &queue,
            || submissions += 1,
        )
        .unwrap();
    assert_eq!(submissions, 1, "only the kept contact's start may submit");
    assert!(removed_scope.is_cancelled() && !kept_scope.is_cancelled());
    assert!(
        !state.peer_scope(removed.peer_id).is_cancelled(),
        "a re-added contact starts afresh"
    );
    assert_eq!(
        state.revision().unwrap(),
        revision,
        "removal must not replace the runtime"
    );
    assert!(state.contact(removed.peer_id).is_none());
    assert!(state.contact(kept.peer_id).is_some());
    assert!(state.desired_peer_scope(removed.peer_id).is_none());
}

#[tokio::test]
async fn only_a_started_contact_is_dialed_when_the_manager_restarts() {
    let state = Arc::new(RuntimeIntent::default());
    let mut contact = Contact::new(
        "Ife Bankole".into(),
        SecretKey::generate().public().to_string(),
    )
    .unwrap();
    state.replace_desired_runtime_infallible(SecretKey::generate(), Vec::new(), Vec::new());
    let dial_targets = || -> Vec<_> {
        state.restart_desired_runtime_infallible();
        state.desired_runtime().unwrap().dial_targets().collect()
    };

    state.update_contact(contact.clone());
    assert!(state.contact(contact.peer_id).is_some());
    assert!(dial_targets().is_empty(), "the contact was only added");

    state.record_start(&contact).await.unwrap();
    contact.set_nickname("Ifẹ́ Bánkọ́lé".into());
    state.update_contact(contact.clone());
    assert_eq!(dial_targets(), [contact.peer_id]);
    let known = state.contact(contact.peer_id).unwrap();
    assert_eq!(known.nickname, "Ifẹ́ Bánkọ́lé");
}

#[tokio::test]
async fn removing_a_contact_while_its_start_waits_on_a_switch_supersedes_the_start() {
    let state = Arc::new(RuntimeIntent::default());
    let contact = Contact::new(
        "Mei Tanaka".into(),
        SecretKey::generate().public().to_string(),
    )
    .unwrap();
    let revision = state.replace_desired_runtime_infallible(
        SecretKey::generate(),
        vec![contact.clone()],
        Vec::new(),
    );
    let (queue, _receiver) = tokio::sync::mpsc::channel(8);
    let directory =
        crate::engine::directory::DirectoryHandle::new(CallSlot::default(), Default::default()).0;
    assert!(
        state
            .mark_runtime_applied(revision, queue, directory)
            .unwrap()
    );

    // A switch is prepared, a start for the existing contact waits behind it,
    // the contact is removed and the switch is dropped without committing.
    let switch = state
        .prepare_switch(
            &CallSlot::default(),
            SecretKey::generate(),
            Vec::new(),
            Vec::new(),
        )
        .await
        .unwrap();
    let mut start = std::pin::pin!(state.record_start(&contact));
    tokio::select! {
        biased;
        _ = &mut start => panic!("a prepared switch must hold the start"),
        _ = std::future::ready(()) => {}
    }
    state.retire_contact(contact.peer_id);
    drop(switch);

    let error = start
        .await
        .err()
        .expect("the removal must supersede the start");
    assert!(matches!(error.kind, ErrorKind::RuntimeSuperseded));
    assert!(
        state.desired_runtime().unwrap().contacts.is_empty(),
        "the waiting start must not add the removed contact back"
    );
    assert!(state.desired_peer_scope(contact.peer_id).is_none());
    assert_eq!(state.desired_infallible().peers.len(), 0);
}

#[tokio::test]
async fn peer_entries_outlive_only_their_holders_and_desired_contacts() {
    let state = Arc::new(RuntimeIntent::default());
    let contact = crate::types::Contact::new(
        "Amara Okafor".into(),
        SecretKey::generate().public().to_string(),
    )
    .unwrap();
    state.replace_desired_runtime_infallible(
        SecretKey::generate(),
        vec![contact.clone()],
        Vec::new(),
    );
    let entries = || state.desired_infallible().peers.len();

    // Refused strangers: each accept takes a scope before the contact check
    // and drops it when the connection is closed.
    for _ in 0..64 {
        drop(state.peer_scope(SecretKey::generate().public()));
    }
    assert_eq!(entries(), 0, "refused strangers must leave no entries");

    // A room peer's entry lives while any worker holds its scope.
    let room_peer = SecretKey::generate().public();
    let room_dial = state.peer_scope(room_peer);
    let room_accept = state.peer_scope(room_peer);
    drop(room_dial);
    assert_eq!(entries(), 1);
    assert!(!room_accept.is_cancelled());
    drop(room_accept);
    assert_eq!(entries(), 0);

    // A desired contact keeps its entry, and so its token, without holders.
    drop(state.desired_peer_scope(contact.peer_id).unwrap());
    assert_eq!(entries(), 1);
    let recorded = state.record_start(&contact).await.unwrap();

    // Removal cancels a held scope and drops the entry. The holder's later
    // release and a re-created entry must not revive the recorded start.
    let accept = state.peer_scope(contact.peer_id);
    state.retire_contact(contact.peer_id);
    assert!(accept.is_cancelled());
    assert_eq!(entries(), 0);
    let fresh = state.peer_scope(contact.peer_id);
    drop(accept);
    assert_eq!(entries(), 1, "a stale release must not drop a newer entry");
    assert!(!fresh.is_cancelled());
    let (queue, _receiver) = tokio::sync::mpsc::channel(8);
    let directory =
        crate::engine::directory::DirectoryHandle::new(CallSlot::default(), Default::default()).0;
    assert!(
        state
            .mark_runtime_applied(recorded.revision, queue.clone(), directory)
            .unwrap()
    );
    let stale = state.submit_if_current(
        recorded.revision,
        contact.peer_id,
        &recorded.peer_token,
        &queue,
        || panic!("a start recorded before the removal must not submit"),
    );
    assert!(matches!(
        stale.unwrap_err().kind,
        super::ErrorKind::RuntimeSuperseded
    ));
    drop(fresh);
    assert_eq!(entries(), 0);
}
