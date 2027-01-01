use super::*;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;

// Real iroh peer ids captured from system-test transcripts.
const BOB_PEER: &str = "5a1f11ff1b2d254f0da4a8902b93356f5cea041fdd89c662adb9ccdb3e66e01b";

const CAROL_PEER: &str = "d51fd0c05f26fa8c107bd70ca8c530a20bf549350a4c214776e8cc941d194fba";

fn contact(id: &str, peer: &str) -> Contact {
    Contact::from_parts(id.to_string(), format!("{id} 🎧"), peer.to_string(), 0.0)
        .expect("valid contact")
}

fn stalls() -> (Stalls, UnboundedReceiver<Event>) {
    let (tx, rx) = unbounded_channel();
    (Stalls::new(tx), rx)
}

fn stalled(event: Event) -> (StallKind, Option<String>) {
    match event {
        Event::CallbackStalled {
            callback,
            contact_id,
        } => (callback, contact_id),
        other => panic!("expected callback_stalled, got {other:?}"),
    }
}

#[tokio::test]
async fn unarmed_calls_pass_without_events() {
    let (stalls, mut events) = stalls();

    timeout(
        Duration::from_secs(1),
        stalls.hold(StallKind::ManagerStopped, StallTarget::Any),
    )
    .await
    .expect("no stall armed");
    stalls.hold_blocking(StallKind::AudioInputOpen);

    assert!(events.try_recv().is_err());
    assert!(!stalls.release(StallKind::ManagerStopped));
}

#[tokio::test]
async fn session_stall_matches_peer_id_strings() {
    let (stalls, mut events) = stalls();
    stalls.arm(StallKind::SessionConnecting, Some(contact("bob", BOB_PEER)));

    timeout(
        Duration::from_secs(1),
        stalls.hold(
            StallKind::SessionConnecting,
            StallTarget::PeerId(CAROL_PEER),
        ),
    )
    .await
    .expect("carol's status must not park");

    let parked = {
        let stalls = stalls.clone();
        tokio::spawn(async move {
            stalls
                .hold(StallKind::SessionConnecting, StallTarget::PeerId(BOB_PEER))
                .await;
        })
    };
    let event = events.recv().await.expect("announced");
    assert_eq!(
        stalled(event),
        (StallKind::SessionConnecting, Some("bob".to_string()))
    );
    assert!(!parked.is_finished());
    stalls.release_all();
    timeout(Duration::from_secs(1), parked)
        .await
        .expect("release_all unparks")
        .expect("task ran");
}

#[tokio::test]
async fn blocking_stall_parks_the_thread_until_released() {
    let (stalls, mut events) = stalls();
    stalls.arm(StallKind::AudioInputOpen, None);

    let parked = {
        let stalls = stalls.clone();
        std::thread::spawn(move || stalls.hold_blocking(StallKind::AudioInputOpen))
    };
    let event = events.recv().await.expect("announced");
    assert_eq!(stalled(event), (StallKind::AudioInputOpen, None));
    assert!(!parked.is_finished());

    stalls.arm(StallKind::AudioInputOpen, None);
    parked.join().expect("thread released");
    assert!(stalls.release(StallKind::AudioInputOpen));
}

#[tokio::test]
async fn blocking_stall_parks_a_current_thread_runtime_until_released() {
    let (stalls, mut events) = stalls();
    stalls.arm(StallKind::AudioInputSampleRate, None);
    let releaser = {
        let stalls = stalls.clone();
        std::thread::spawn(move || {
            let event = events.blocking_recv().expect("announced");
            assert!(stalls.release(StallKind::AudioInputSampleRate));
            stalled(event)
        })
    };

    stalls.hold_blocking(StallKind::AudioInputSampleRate);

    assert_eq!(
        releaser.join().expect("the releaser ran"),
        (StallKind::AudioInputSampleRate, None)
    );
}

#[test]
fn prompt_crash_is_one_shot_and_contact_scoped() {
    let (stalls, mut events) = stalls();
    assert!(!stalls.take_prompt_crash("alice"), "nothing armed");

    stalls.arm_prompt_crash(Some("alice".to_string()));
    assert!(!stalls.take_prompt_crash("zoë"), "another contact's prompt");
    assert!(stalls.take_prompt_crash("alice"));
    assert!(
        !stalls.take_prompt_crash("alice"),
        "consumed by the first prompt"
    );

    match events.try_recv().expect("crash announced") {
        Event::CallbackCrashed {
            callback,
            contact_id,
        } => assert_eq!(
            (callback.as_str(), contact_id.as_str()),
            ("accept_call", "alice")
        ),
        other => panic!("unexpected {other:?}"),
    }
    assert!(
        events.try_recv().is_err(),
        "only the consumed crash is announced"
    );
}
