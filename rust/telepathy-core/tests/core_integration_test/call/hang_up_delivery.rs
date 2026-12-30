//! A hang-up reaches the peer whatever happens to the connection that should carry it.

use crate::harness::{
    CallbackSpec, DEFAULT_SAMPLE_RATE, ManagerLifecycle, PendingAcceptProbe, build_client_with,
    init_test_tracing, shared_relay_map, wait_for_initial_sessions,
};
use iroh::SecretKey;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CodecConfig, Contact};
use tokio::time::{Instant, sleep};

/// An offer expires by itself after ten seconds, and the test sees the prompt a little late.
const EXPIRES_AFTER: Duration = Duration::from_millis(9_500);

/// The user hangs up and saves new network settings at once, which restarts the manager.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_right_before_a_restart_stops_the_ringing() {
    init_test_tracing();
    let (alice_key, bob_key) = (SecretKey::generate(), SecretKey::generate());
    let alice_contact = Contact::new("Zoë Kravitz".into(), alice_key.public().to_string()).unwrap();
    let bob_contact = Contact::new("Bartłomiej Żak".into(), bob_key.public().to_string()).unwrap();
    let prompts = PendingAcceptProbe::default();
    let client = async |key, contact: &Contact, spec| {
        let host = MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        );
        build_client_with(
            shared_relay_map(),
            key,
            vec![contact.clone()],
            &CodecConfig::new(true, true, 5.0),
            host,
            Arc::default(),
            spec,
        )
        .await
    };
    let restartable = CallbackSpec {
        lifecycle: ManagerLifecycle::Restartable,
        ..Default::default()
    };
    let alice = client(alice_key, &bob_contact, restartable).await;
    let probed = CallbackSpec {
        accept_probe: Some(prompts.clone()),
        ..Default::default()
    };
    let bob = client(bob_key, &alice_contact, probed).await;
    alice.telepathy.start_session(&bob_contact).await;
    wait_for_initial_sessions(&alice, &bob_contact, &bob, &alice_contact).await;

    // The app pauses a caller that gives up on more calls in a row.
    for round in 1..=3 {
        alice.telepathy.start_call(&bob_contact).await.unwrap();
        prompts.wait_opened_count(round).await;

        let rings_since = Instant::now();

        let bob_stops_ringing = async {
            while prompts.cancelled.load(Relaxed) < round {
                sleep(Duration::from_millis(10)).await;
            }
            rings_since.elapsed()
        };
        let hang_up_and_restart = async {
            alice.telepathy.end_call().await;
            alice.telepathy.restart_manager().await.unwrap();
        };
        let (rang_for, ()) = tokio::join!(bob_stops_ringing, hang_up_and_restart);
        assert!(
            rang_for < EXPIRES_AFTER,
            "Bob rang for {rang_for:?} in round {round}, until the offer expired"
        );
    }
    alice.telepathy.shutdown().await;
    bob.telepathy.shutdown().await;
}
