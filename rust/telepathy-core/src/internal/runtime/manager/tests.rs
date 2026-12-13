//! Start submission against a bounded dial queue the test owns, so a full
//! queue stays full exactly as long as the test decides.
use super::{ManagerHandle, START_QUEUE_CAPACITY};
use crate::internal::directory::DirectoryHandle;
use crate::internal::error::ErrorKind;
use crate::internal::runtime::TelepathyCore;
use crate::native::NativeCallbacks;
use crate::overlay::Overlay;
use crate::types::{CodecConfig, Contact, NetworkConfig, ScreenshareConfig};
use iroh::{PublicKey, SecretKey};
use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;
use telepathy_audio::devices::CpalAudioHost;
use tokio::sync::mpsc::{Receiver, channel};
use tokio::time::timeout;

const TEST_TIMEOUT: Duration = Duration::from_secs(5);

type Core = TelepathyCore<NativeCallbacks, CpalAudioHost>;

fn core() -> Core {
    TelepathyCore::new(
        CpalAudioHost::new(),
        &NetworkConfig::default(),
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &CodecConfig::default(),
        NativeCallbacks::new(
            |_, _, _, _| {},
            |_| Box::pin(async { None }),
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
            |_| Box::pin(async { Vec::new() }),
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
        ),
    )
}

fn started() -> ManagerHandle {
    ManagerHandle {
        started: true,
        task: Default::default(),
    }
}

fn contact(nickname: &str) -> Contact {
    Contact::new(nickname.into(), SecretKey::generate().public().to_string())
        .unwrap_or_else(|error| panic!("contact construction failed: {}", error.message))
}

/// Publishes readiness for the current revision with a queue nobody drains
/// until the test receives from it, as a manager blocked after a dequeue.
async fn ready(core: &Core) -> (Receiver<(PublicKey, u64)>, DirectoryHandle) {
    let runtime = &core.core_state.runtime;
    runtime.set_identity(SecretKey::generate()).await;
    let (queue, starts) = channel(START_QUEUE_CAPACITY);
    let directory = directory(core);
    assert!(
        runtime
            .mark_runtime_applied(runtime.revision().unwrap(), queue, directory.clone())
            .unwrap()
    );
    (starts, directory)
}

fn directory(core: &Core) -> DirectoryHandle {
    let (directory, task) = DirectoryHandle::new(
        core.core_state.call_slot.clone(),
        Arc::clone(&core.core_state.audio),
    );
    tokio::spawn(task.run());
    directory
}

async fn fill(manager: &ManagerHandle, core: &Core) -> Vec<Contact> {
    let contacts: Vec<_> = (1..=START_QUEUE_CAPACITY)
        .map(|index| contact(&format!("Okafor household {index}")))
        .collect();
    for contact in &contacts {
        timeout(TEST_TIMEOUT, manager.start_session(core, contact))
            .await
            .expect("a start with queue space must not wait")
            .expect("submit a start while the queue has space");
    }
    contacts
}

async fn assert_pending(mut future: Pin<&mut impl Future>, reason: &str) {
    let pending = tokio::task::unconstrained(poll_fn(|cx| {
        Poll::Ready(future.as_mut().poll(cx).is_pending())
    }))
    .await;
    assert!(pending, "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_prepare_resumes_a_start_stalled_on_a_full_queue() {
    let core = core();
    let manager = started();
    let (mut starts, directory) = ready(&core).await;
    let queued = fill(&manager, &core).await;

    let late = contact("Noor Haddad");
    let mut start = pin!(manager.start_session(&core, &late));
    assert_pending(start.as_mut(), "a start must wait for queue space").await;

    // The waiting start holds neither the gate nor capacity, so a switch can
    // prepare while it waits.
    let prepared = timeout(
        TEST_TIMEOUT,
        core.core_state.runtime.prepare_switch(
            &core.core_state.call_slot,
            SecretKey::generate(),
            Vec::new(),
        ),
    )
    .await
    .expect("prepare must not wait behind a start stalled on the queue")
    .expect("prepare a replacement identity");

    let (first, _) = starts.recv().await.expect("the first queued start");
    assert_eq!(first, queued[0].peer_id);
    assert_pending(
        start.as_mut(),
        "capacity alone must not let a start past the prepared switch",
    )
    .await;

    drop(prepared);
    timeout(TEST_TIMEOUT, start)
        .await
        .expect("dropping the prepared switch must resume the start")
        .expect("submit the waiting start");
    for expected in &queued[1..] {
        let (peer, _) = starts.recv().await.expect("a queued start");
        assert_eq!(peer, expected.peer_id, "queued starts keep their order");
    }
    let (peer, attempt) = starts.recv().await.expect("the resumed start");
    assert_eq!(peer, late.peer_id);
    assert!(
        directory
            .is_current_direct_attempt(late.peer_id, attempt)
            .await,
        "the submitted attempt must be the peer's live attempt"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn committing_prepare_supersedes_a_start_stalled_on_a_full_queue() {
    let core = core();
    let manager = started();
    let runtime = &core.core_state.runtime;
    let _ready = ready(&core).await;
    fill(&manager, &core).await;

    let late = contact("Noor Haddad");
    let mut start = pin!(manager.start_session(&core, &late));
    assert_pending(start.as_mut(), "a start must wait for queue space").await;

    let prepared = timeout(
        TEST_TIMEOUT,
        runtime.prepare_switch(
            &core.core_state.call_slot,
            SecretKey::generate(),
            Vec::new(),
        ),
    )
    .await
    .expect("prepare must not wait behind a start stalled on the queue")
    .expect("prepare a replacement identity");
    let mut commit = pin!(prepared.commit());
    assert_pending(commit.as_mut(), "commit waits for replacement readiness").await;

    let error = timeout(TEST_TIMEOUT, start)
        .await
        .expect("the stale start must settle without queue space")
        .expect_err("a start for the replaced runtime must not be submitted");
    assert_eq!(
        error.to_string(),
        crate::internal::error::Error::from(ErrorKind::RuntimeSuperseded).to_string()
    );

    let (queue, _replacement_starts) = channel(START_QUEUE_CAPACITY);
    assert!(
        runtime
            .mark_runtime_applied(runtime.revision().unwrap(), queue, directory(&core))
            .unwrap()
    );
    timeout(TEST_TIMEOUT, commit)
        .await
        .expect("commit must finish once the replacement is ready")
        .expect("apply the replacement runtime");
    assert!(
        runtime.desired_runtime().unwrap().contacts.is_empty(),
        "no contact recorded under the old identity may reach the replacement"
    );
}
