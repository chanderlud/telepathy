use crate::harness::{
    CallbackCapturingAudioHost, DEFAULT_SAMPLE_RATE, OutputOpenGate, StreamErrorProbe,
    assert_call_slot_idle, build_client, call_state_snapshot, init_test_tracing, shared_relay_map,
    simulated_stream_error, sorted_room_members, wait_for_call_ended_contains, wait_for_sessions,
    wait_for_slot_idle,
};
use iroh::SecretKey;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact};

/// The room cannot act while the driver opens a speaker for a member. A microphone that
/// fails meanwhile ends the room afterwards. See `room-2-1` in
/// docs/findings/2026-12-18-network-race-audit/room-2.md.
#[tokio::test(flavor = "multi_thread")]
async fn a_microphone_that_fails_while_a_speaker_opens_still_ends_the_room() {
    init_test_tracing();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = (SecretKey::generate(), SecretKey::generate());
    let contact = |name: &str, key: &SecretKey| {
        Contact::new(name.to_string(), key.public().to_string()).unwrap()
    };
    let (contact_a, contact_b) = (contact("Amara Okafor", &key_a), contact("Björn", &key_b));
    let members = sorted_room_members(&contact_a, &contact_b);
    let microphone = StreamErrorProbe::new();
    let speaker = OutputOpenGate::default();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let client_a = build_client(
        shared_relay_map(),
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        CallbackCapturingAudioHost::new(microphone.clone(), StreamErrorProbe::new())
            .with_output_open_gate(speaker.clone()),
        call_states.clone(),
    )
    .await;
    let client_b = build_client(
        shared_relay_map(),
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::default(),
    )
    .await;
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a.telepathy.join_room(members.clone()).await.unwrap();
    client_b.telepathy.join_room(members).await.unwrap();
    let opening = speaker.clone();
    tokio::task::spawn_blocking(move || opening.wait_until_entered())
        .await
        .unwrap();

    microphone.trigger(simulated_stream_error("microphone unplugged"));
    speaker.release();

    wait_for_call_ended_contains(&call_states, "Microphone", false, "the room").await;
    wait_for_slot_idle(&client_a, &contact_a.get_peer_id().to_string()).await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_input_task_panic_clears_ownership_and_notifies_once() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let host = CallbackCapturingAudioHost::new(
        crate::harness::StreamErrorProbe::new(),
        crate::harness::StreamErrorProbe::new(),
    );
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(true, true, 5.0),
        host.clone(),
        call_states.clone(),
    )
    .await;

    client
        .telepathy
        .join_room(vec![])
        .await
        .expect("room should start before its input task panics");
    host.panic_input.store(true, Relaxed);

    wait_for_call_ended_contains(
        &call_states,
        "Microphone error",
        false,
        "room input task panic",
    )
    .await;
    wait_for_slot_idle(&client, "room input task panic should release its slot").await;
    assert!(client.telepathy.current_room_generation().await.is_none());
    assert_call_slot_idle(&client, "room input task panic should leave slot idle");
    assert_eq!(
        call_state_snapshot(&call_states)
            .iter()
            .filter(|state| matches!(state, CallState::CallEnded(_, _)))
            .count(),
        1,
        "room input task panic must emit exactly one terminal callback"
    );

    client.telepathy.shutdown().await;
}
