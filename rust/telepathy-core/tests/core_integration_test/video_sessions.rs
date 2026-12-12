use super::common::{
    DEFAULT_SAMPLE_RATE, ManagerLifecycle, TwoClientShutdownGuard, build_client_with_options,
    init_test_tracing, shared_relay_map, wait_for_connected, wait_for_initial_sessions,
};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::types::{
    CallState, CodecConfig, Contact, VideoCapabilityAvailability, VideoSource, VideoStartOutcome,
    VideoUnavailable,
};
use tokio::time::timeout;

#[tokio::test(flavor = "multi_thread")]
async fn idle_session_rejects_video_before_active_call_uses_existing_behavior() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = iroh::SecretKey::generate();
    let key_b = iroh::SecretKey::generate();
    let contact_a = Contact::new("video-client-a".to_string(), key_a.public().to_string())
        .expect("contact a must be valid");
    let contact_b = Contact::new("video-client-b".to_string(), key_b.public().to_string())
        .expect("contact b must be valid");
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let mut client_a = build_client_with_options(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::clone(&call_states_a),
        None,
        ManagerLifecycle::RevisionCycles(2),
    )
    .await;
    let mut client_b = build_client_with_options(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::clone(&call_states_b),
        None,
        ManagerLifecycle::RevisionCycles(2),
    )
    .await;
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    for _ in 0..2 {
        assert_eq!(
            client_a
                .telepathy
                .request_video_source(&contact_b, VideoSource::Display)
                .await,
            VideoStartOutcome::NoSession
        );
    }
    assert_eq!(
        client_a.telepathy.inner.core_state.call_slot.current(),
        CallSlotState::Idle
    );

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("caller must start the real two-peer call");
    wait_for_connected(&call_states_a, "video sender").await;
    wait_for_connected(&call_states_b, "video receiver").await;

    let capabilities = client_a.telepathy.video_capabilities().await;
    let expected_reason = match capabilities.send {
        VideoCapabilityAvailability::Unavailable(reason) => reason,
        VideoCapabilityAvailability::Available
            if capabilities
                .send_sources
                .iter()
                .any(|s| s.source == VideoSource::Display) =>
        {
            VideoUnavailable::ConfigurationUnavailable
        }
        VideoCapabilityAvailability::Available => {
            VideoUnavailable::SourceUnavailable(VideoSource::Display)
        }
    };
    let outcome = client_a
        .telepathy
        .request_video_source(&contact_b, VideoSource::Display)
        .await;

    assert_eq!(outcome, VideoStartOutcome::Unavailable(expected_reason));

    assert!(
        !call_states_a
            .lock()
            .unwrap()
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(_, _)))
    );

    timeout(Duration::from_secs(15), client_a.telepathy.end_call())
        .await
        .expect("call teardown must not hang after a no-config screenshare request");
    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.stop_session_and_wait_for_runtime(&contact_b).await;
    client_b.stop_session_and_wait_for_runtime(&contact_a).await;
    assert_eq!(
        client_a.telepathy.inner.core_state.call_slot.current(),
        CallSlotState::Idle
    );

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
