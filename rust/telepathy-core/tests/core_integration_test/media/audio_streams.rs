use crate::common::{
    CallbackCapturingAudioHost, CallbackSpec, DEFAULT_SAMPLE_RATE, InputSampleRateGate,
    ManagerLifecycle, PendingAcceptProbe, RecordingOutput, RoomEventKind, SequencedInput,
    StreamErrorProbe, TwoClientShutdownGuard, assert_call_slot_idle, assert_no_call_ended_contains,
    assert_room_event_sequence, build_client, build_client_with, build_client_with_accept_probe,
    call_state_snapshot, init_test_tracing, observe, shared_relay_map, simulated_device_changed,
    simulated_realtime_denied, simulated_stream_error, simulated_xrun, sorted_room_members,
    stream_error_scenario, wait_for_call_ended_contains, wait_for_connected,
    wait_for_initial_sessions, wait_for_no_extra_room_leave, wait_for_room_join_count,
    wait_for_room_leave_count, wait_for_slot_idle, wait_for_slot_room_call,
};

use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::CpalError;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::error::{Error, ErrorKind};
use telepathy_core::types::Contact;
use telepathy_core::types::{CallState, CodecConfig};

#[tokio::test(flavor = "multi_thread")]
async fn audio_frames_play_in_order() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(false, false, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let playback = RecordingOutput::default();

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            SequencedInput::new(DEFAULT_SAMPLE_RATE),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Default::default(),
    )
    .await;

    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            playback.clone(),
            DEFAULT_SAMPLE_RATE,
        ),
        Default::default(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;

    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a.telepathy.set_input_volume(0.0);
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("start audio call");
    playback.wait_for_frames(30).await;

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    let log = playback.frames();
    assert!(
        *log.first().unwrap() <= 50,
        "expected first recovered index near stream start, got {}",
        log.first().unwrap()
    );
    for window in log.windows(2) {
        assert!(
            window[1] > window[0],
            "playback index out of order: {} followed by {}",
            window[0],
            window[1]
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_test_input_stream_error_propagates_and_clears_state() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(false, false, 5.0);

    let key = SecretKey::generate();
    let contact = Contact::new("audio-test-client".to_string(), key.public().to_string())
        .expect("contact invalid");

    let input_error_probe = StreamErrorProbe::new();
    let output_error_probe = StreamErrorProbe::new();
    let client = build_client_with(
        relay_map,
        key,
        vec![contact],
        &codec_config,
        CallbackCapturingAudioHost::new(input_error_probe.clone(), output_error_probe),
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        },
    )
    .await;

    let (result, ()) = tokio::join!(async { client.telepathy.audio_test().await }, async {
        input_error_probe.wait_captured().await;
        input_error_probe.trigger(simulated_stream_error(
            "simulated input device disconnected",
        ));
    });

    let error = result.expect_err("audio_test should fail when input stream errors");
    assert!(
        error
            .to_string()
            .contains("simulated input device disconnected"),
        "expected propagated disconnect error, got {error}"
    );
    assert_call_slot_idle(
        &client,
        "audio_test should leave the call slot idle after cleanup",
    );

    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn call_07_a_dropped_audio_test_frees_the_call_slot() {
    init_test_tracing();
    let key = SecretKey::generate();
    let contact = Contact::new("Zoë Kravitz".to_string(), key.public().to_string()).unwrap();
    let input_probe = StreamErrorProbe::new();
    let client = build_client_with(
        shared_relay_map(),
        key,
        vec![contact],
        &CodecConfig::new(false, false, 5.0),
        CallbackCapturingAudioHost::new(input_probe.clone(), StreamErrorProbe::new()),
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        },
    )
    .await;

    tokio::select! {
        result = client.telepathy.audio_test() => panic!("nothing ended the test: {result:?}"),
        _ = input_probe.wait_captured() => {}
    }

    assert_call_slot_idle(&client, "the dropped test releases its slot");
    client
        .telepathy
        .restart_manager()
        .await
        .expect("nothing holds the call slot any more");
    client.telepathy.shutdown().await;
}

/// CALL-07: the levels of a dropped test must not reach the settings page or a later call.
#[tokio::test(flavor = "multi_thread")]
async fn call_07_a_dropped_audio_test_stops_reporting_levels() {
    init_test_tracing();
    let (reported, mut reports) = tokio::sync::mpsc::unbounded_channel();
    let client = build_client_with(
        shared_relay_map(),
        SecretKey::generate(),
        Vec::new(),
        &CodecConfig::new(false, false, 5.0),
        CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new()),
        Arc::default(),
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            statistics: Some(observe(move |_| {
                let _ = reported.send(());
                Box::pin(async {})
            })),
            ..Default::default()
        },
    )
    .await;

    tokio::select! {
        result = client.telepathy.audio_test() => panic!("nothing ended the test: {result:?}"),
        _ = reports.recv() => {}
    }

    // A running test reports every 100 ms. Its last report resets the levels.
    let stopped = tokio::time::timeout(Duration::from_secs(5), async {
        while let Ok(Some(())) = tokio::time::timeout(Duration::from_secs(1), reports.recv()).await
        {
        }
    })
    .await;
    assert!(stopped.is_ok(), "the dropped test still reports its levels");
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_test_output_stream_error_propagates_and_clears_state() {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(false, false, 5.0);

    let key = SecretKey::generate();
    let contact = Contact::new("audio-test-client".to_string(), key.public().to_string())
        .expect("contact invalid");

    let input_error_probe = StreamErrorProbe::new();
    let output_error_probe = StreamErrorProbe::new();
    let client = build_client_with(
        relay_map,
        key,
        vec![contact],
        &codec_config,
        CallbackCapturingAudioHost::new(input_error_probe, output_error_probe.clone()),
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        },
    )
    .await;

    let (result, ()) = tokio::join!(async { client.telepathy.audio_test().await }, async {
        output_error_probe.wait_captured().await;
        output_error_probe.trigger(simulated_stream_error(
            "simulated output device disconnected",
        ));
    });

    let error = result.expect_err("audio_test should fail when output stream errors");
    assert!(
        error
            .to_string()
            .contains("simulated output device disconnected"),
        "expected propagated disconnect error, got {error}"
    );
    assert_call_slot_idle(
        &client,
        "audio_test should leave the call slot idle after cleanup",
    );

    client.telepathy.shutdown().await;
}

/// The request must register at once, because its future has not run at the `end_call`.
#[tokio::test(flavor = "multi_thread")]
async fn audio_test_ended_before_it_runs_never_opens_a_device() {
    init_test_tracing();
    let key = SecretKey::generate();
    let contact = Contact::new("Ingrid Bergström".to_string(), key.public().to_string())
        .expect("contact invalid");
    let input_probe = StreamErrorProbe::new();
    let client = build_client_with(
        shared_relay_map(),
        key,
        vec![contact],
        &CodecConfig::new(false, false, 5.0),
        CallbackCapturingAudioHost::new(input_probe.clone(), StreamErrorProbe::new()),
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        },
    )
    .await;

    let requested = client.telepathy.audio_test();
    client.telepathy.end_call().await;
    let result = tokio::time::timeout(Duration::from_secs(10), requested)
        .await
        .expect("an audio test ended before it ran must return");
    result.expect("an audio test ended by end_call reports success");
    assert!(
        !input_probe.captured(),
        "the ended audio test opened the microphone"
    );
    assert_call_slot_idle(&client, "the ended audio test never holds the slot");

    // The ended request leaves nothing registered: the next test runs and stops.
    let (result, ()) = tokio::join!(client.telepathy.audio_test(), async {
        input_probe.wait_captured().await;
        client.telepathy.end_call().await;
    });
    result.expect("a later audio test runs until end_call");
    assert_call_slot_idle(&client, "the later audio test releases the slot");

    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_audio_test_during_a_room_is_refused_and_leaves_the_room_open() {
    init_test_tracing();
    let call_states = Arc::default();
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(false, false, 5.0),
        CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new()),
        Arc::clone(&call_states),
    )
    .await;
    client.telepathy.join_room(vec![]).await.unwrap();
    let room = client.telepathy.current_room_generation().await;
    assert!(room.is_some());

    let refused = client.telepathy.audio_test().await;

    let error = refused.expect_err("the room has the microphone");
    let already_active = Error::from(ErrorKind::CallAlreadyActive);
    assert_eq!(error.to_string(), already_active.to_string());
    assert_eq!(client.telepathy.current_room_generation().await, room);
    client.telepathy.end_call().await;
    assert_call_slot_idle(&client, "the room ends as usual");
    let ended = |state: &CallState| matches!(state, CallState::CallEnded(..));
    assert!(!call_state_snapshot(&call_states).iter().any(ended));
    // The refused request leaves nothing behind that could refuse or end the next one.
    let next =
        tokio::time::timeout(Duration::from_millis(300), client.telepathy.audio_test()).await;
    assert!(
        next.is_err(),
        "the next test runs until it is ended: {next:?}"
    );
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_audio_test_whose_microphone_disappears_fails_and_can_be_repeated() {
    init_test_tracing();
    let microphone = InputSampleRateGate::default();
    let input_probe = StreamErrorProbe::new();
    let client = build_client(
        shared_relay_map(),
        SecretKey::generate(),
        vec![],
        &CodecConfig::new(false, false, 5.0),
        CallbackCapturingAudioHost::new(input_probe.clone(), StreamErrorProbe::new())
            .with_input_sample_rate_gate(microphone.clone()),
        Arc::default(),
    )
    .await;

    microphone.release_failing_one();
    let failed = client.telepathy.audio_test().await;

    let error = failed.expect_err("the microphone is gone");
    assert!(error.to_string().contains("not found"), "{error}");
    assert_call_slot_idle(&client, "the failed test releases the slot");
    let (repeated, ()) = tokio::join!(client.telepathy.audio_test(), async {
        input_probe.wait_captured().await;
        client.telepathy.end_call().await;
    });
    repeated.expect("the next test runs until it is ended");
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn normal_call_input_stream_error_surfaces_local_message() {
    normal_call_stream_error_surfaces_local_message(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn normal_call_output_stream_error_surfaces_local_message() {
    normal_call_stream_error_surfaces_local_message(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_input_stream_error_surfaces_local_message() {
    room_stream_error_surfaces_local_message(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_output_stream_error_surfaces_local_message() {
    room_stream_error_surfaces_local_message(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn room_input_stream_error_removes_only_failing_peer() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let key_c = SecretKey::generate();
    let contact_a = Contact::new(
        "room-stream-error-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "room-stream-error-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");
    let contact_c = Contact::new(
        "room-stream-error-client-c".to_string(),
        key_c.public().to_string(),
    )
    .expect("contact c invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let peer_c = contact_c.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let call_states_c = Arc::new(Mutex::new(Vec::new()));
    let mut room_members = vec![peer_a.clone(), peer_b.clone(), peer_c.clone()];
    room_members.sort();
    let input_error_probe = StreamErrorProbe::new();
    let output_error_probe = StreamErrorProbe::new();

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone(), contact_c.clone()],
        &codec_config,
        CallbackCapturingAudioHost::new(input_error_probe.clone(), output_error_probe),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone(), contact_c.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_b.clone(),
    )
    .await;
    let client_c = build_client(
        relay_map,
        key_c,
        vec![contact_a.clone(), contact_b.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_c.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_a.telepathy.start_session(&contact_c).await;
    client_b.telepathy.start_session(&contact_a).await;
    client_b.telepathy.start_session(&contact_c).await;
    client_c.telepathy.start_session(&contact_a).await;
    client_c.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_initial_sessions(&client_a, &contact_c, &client_c, &contact_a).await;
    wait_for_initial_sessions(&client_b, &contact_c, &client_c, &contact_b).await;

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client b should join room");
    client_c
        .telepathy
        .join_room(room_members)
        .await
        .expect("client c should join room");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_a, &peer_c, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_c, 1).await;
    wait_for_room_join_count(&call_states_c, &peer_a, 1).await;
    wait_for_room_join_count(&call_states_c, &peer_b, 1).await;

    input_error_probe.wait_captured().await;
    input_error_probe.trigger(simulated_stream_error(
        "simulated input device disconnected",
    ));

    wait_for_call_ended_contains(&call_states_a, "Microphone error", false, "room client a").await;
    wait_for_room_leave_count(&call_states_b, &peer_a, 1).await;
    wait_for_room_leave_count(&call_states_c, &peer_a, 1).await;
    wait_for_no_extra_room_leave(&call_states_b, &peer_c, 0, Duration::from_secs(1)).await;
    wait_for_no_extra_room_leave(&call_states_c, &peer_b, 0, Duration::from_secs(1)).await;
    wait_for_slot_idle(&client_a, &peer_b).await;
    wait_for_slot_room_call(&client_b, "room client b after peer audio error").await;
    wait_for_slot_room_call(&client_c, "room client c after peer audio error").await;

    for (label, states) in [
        ("room client b", call_state_snapshot(&call_states_b)),
        ("room client c", call_state_snapshot(&call_states_c)),
    ] {
        assert!(
            states
                .iter()
                .all(|state| !matches!(state, CallState::CallEnded(_, _))),
            "{label} should receive RoomLeave without ending its room call; states were {states:?}"
        );
    }

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
    client_c.telepathy.shutdown().await;
}

async fn room_stream_error_surfaces_local_message(trigger_input: bool) {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "room-stream-error-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "room-stream-error-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");

    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let room_members = sorted_room_members(&contact_a, &contact_b);
    let input_error_probe = StreamErrorProbe::new();
    let output_error_probe = StreamErrorProbe::new();

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        CallbackCapturingAudioHost::new(input_error_probe.clone(), output_error_probe.clone()),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client(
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
        call_states_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };

    client_a
        .telepathy
        .join_room(room_members.clone())
        .await
        .expect("client a should join room");
    client_b
        .telepathy
        .join_room(room_members)
        .await
        .expect("client b should join room");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;
    wait_for_room_join_count(&call_states_b, &peer_a, 1).await;

    let (probe, expected_message, simulated_message) =
        stream_error_scenario(trigger_input, &input_error_probe, &output_error_probe);
    probe.wait_captured().await;
    probe.trigger(simulated_stream_error(simulated_message));

    wait_for_call_ended_contains(&call_states_a, expected_message, false, "room client a").await;
    wait_for_room_leave_count(&call_states_b, &peer_a, 1).await;
    wait_for_slot_idle(&client_a, &peer_b).await;
    wait_for_slot_room_call(&client_b, "room client b after remote stream error").await;

    let states_b = call_state_snapshot(&call_states_b);
    assert_room_event_sequence(
        &states_b,
        &peer_a,
        [RoomEventKind::Join, RoomEventKind::Leave],
    );
    assert!(
        states_b
            .iter()
            .all(|state| !matches!(state, CallState::CallEnded(_, _))),
        "remote room member should receive RoomLeave without ending its room call; states were {states_b:?}"
    );

    shutdown_guard.disarm();
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

async fn normal_call_stream_error_surfaces_local_message(trigger_input: bool) {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "stream-error-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "stream-error-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let input_error_probe = StreamErrorProbe::new();
    let output_error_probe = StreamErrorProbe::new();
    let accept_probe_b = PendingAcceptProbe::default();

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        CallbackCapturingAudioHost::new(input_error_probe.clone(), output_error_probe.clone()),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client_with_accept_probe(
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
        call_states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;
    client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("bob should accept the call");

    wait_for_connected(&call_states_a, "alice").await;
    wait_for_connected(&call_states_b, "bob").await;
    accept_probe_b.wait_cancelled().await;

    let (probe, expected_message, simulated_message) =
        stream_error_scenario(trigger_input, &input_error_probe, &output_error_probe);
    probe.wait_captured().await;
    probe.trigger(simulated_stream_error(simulated_message));

    wait_for_call_ended_contains(&call_states_a, expected_message, false, "alice").await;
    wait_for_call_ended_contains(&call_states_b, "Audio device error", true, "bob").await;
    assert_no_call_ended_contains(&call_states_b, simulated_message, "bob");

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_test_input_realtime_denied_keeps_stream_running() {
    audio_test_stream_diagnostic_keeps_stream_running(true, simulated_realtime_denied()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_test_output_realtime_denied_keeps_stream_running() {
    audio_test_stream_diagnostic_keeps_stream_running(false, simulated_realtime_denied()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn normal_call_input_realtime_denied_keeps_call_connected() {
    normal_call_stream_diagnostic_keeps_call_connected(true, simulated_realtime_denied()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn normal_call_output_realtime_denied_keeps_call_connected() {
    normal_call_stream_diagnostic_keeps_call_connected(false, simulated_realtime_denied()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_test_input_xrun_keeps_stream_running() {
    audio_test_stream_diagnostic_keeps_stream_running(true, simulated_xrun()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_test_output_xrun_keeps_stream_running() {
    audio_test_stream_diagnostic_keeps_stream_running(false, simulated_xrun()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn normal_call_input_xrun_keeps_call_connected() {
    normal_call_stream_diagnostic_keeps_call_connected(true, simulated_xrun()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn normal_call_output_xrun_keeps_call_connected() {
    normal_call_stream_diagnostic_keeps_call_connected(false, simulated_xrun()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_test_input_device_change_keeps_stream_running() {
    audio_test_stream_diagnostic_keeps_stream_running(true, simulated_device_changed()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_test_output_device_change_keeps_stream_running() {
    audio_test_stream_diagnostic_keeps_stream_running(false, simulated_device_changed()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn normal_call_input_device_change_keeps_call_connected() {
    normal_call_stream_diagnostic_keeps_call_connected(true, simulated_device_changed()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn normal_call_output_device_change_keeps_call_connected() {
    normal_call_stream_diagnostic_keeps_call_connected(false, simulated_device_changed()).await;
}

/// The stream keeps its error callback, so a later fatal error is the one that ends the
/// test.
async fn audio_test_stream_diagnostic_keeps_stream_running(
    trigger_input: bool,
    diagnostic: CpalError,
) {
    init_test_tracing();
    let relay_map = shared_relay_map();

    let codec_config = CodecConfig::new(false, false, 5.0);

    let key = SecretKey::generate();
    let contact = Contact::new(
        "stream-diagnostic-audio-test".to_string(),
        key.public().to_string(),
    )
    .expect("contact invalid");

    let input_error_probe = StreamErrorProbe::new();
    let output_error_probe = StreamErrorProbe::new();
    let client = build_client_with(
        relay_map,
        key,
        vec![contact],
        &codec_config,
        CallbackCapturingAudioHost::new(input_error_probe.clone(), output_error_probe.clone()),
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        },
    )
    .await;

    let (probe, _, simulated_message) =
        stream_error_scenario(trigger_input, &input_error_probe, &output_error_probe);
    let diagnostic_text = diagnostic.to_string();
    let (result, ()) = tokio::join!(async { client.telepathy.audio_test().await }, async {
        probe.wait_captured().await;
        probe.trigger_retained(diagnostic);
        probe.trigger(simulated_stream_error(simulated_message));
    });

    let error = result.expect_err("audio_test should fail on the later fatal stream error");
    let rendered = error.to_string();
    assert!(
        rendered.contains(simulated_message),
        "audio_test should end on the fatal stream error, got {rendered}"
    );
    assert!(
        !rendered.contains(&diagnostic_text),
        "{diagnostic_text:?} must not end the audio test, got {rendered}"
    );
    assert_call_slot_idle(
        &client,
        "audio_test should leave the call slot idle after cleanup",
    );

    client.telepathy.shutdown().await;
}

/// A later user hangup is then silent on both sides.
async fn normal_call_stream_diagnostic_keeps_call_connected(
    trigger_input: bool,
    diagnostic: CpalError,
) {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new(
        "stream-diagnostic-client-a".to_string(),
        key_a.public().to_string(),
    )
    .expect("contact a invalid");
    let contact_b = Contact::new(
        "stream-diagnostic-client-b".to_string(),
        key_b.public().to_string(),
    )
    .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let input_error_probe = StreamErrorProbe::new();
    let output_error_probe = StreamErrorProbe::new();
    let accept_probe_b = PendingAcceptProbe::default();

    let client_a = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        CallbackCapturingAudioHost::new(input_error_probe.clone(), output_error_probe.clone()),
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client_with_accept_probe(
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
        call_states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;

    // Use one transport for the diagnostic. Reciprocal dials can replace a
    // session before both monitors report Connected, stranding this fixture
    // before either audio stream opens. Collision tests exercise that race.
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice should start the outgoing call");
    accept_probe_b.wait_opened().await;
    client_b
        .telepathy
        .start_call(&contact_a)
        .await
        .expect("bob should accept the call");

    wait_for_connected(&call_states_a, "alice").await;
    wait_for_connected(&call_states_b, "bob").await;
    accept_probe_b.wait_cancelled().await;

    let (probe, local_failure_message, _) =
        stream_error_scenario(trigger_input, &input_error_probe, &output_error_probe);
    probe.wait_captured().await;
    // The callback sends synchronously and the call controller polls stream
    // errors before hangups, so a fatal classification would end the call with
    // device-error copy before this hangup is seen.
    let diagnostic_text = diagnostic.to_string();
    probe.trigger_retained(diagnostic);
    client_a.telepathy.end_call().await;

    wait_for_call_ended_contains(&call_states_b, "", true, "bob").await;
    for (label, states) in [
        ("alice", call_state_snapshot(&call_states_a)),
        ("bob", call_state_snapshot(&call_states_b)),
    ] {
        assert!(
            states.iter().all(|state| !matches!(
                state,
                CallState::CallEnded(message, _) if !message.is_empty()
            )),
            "{label} should only see a silent hangup after {diagnostic_text:?}; states were {states:?}"
        );
    }
    assert_no_call_ended_contains(&call_states_a, local_failure_message, "alice");
    assert_no_call_ended_contains(&call_states_b, "Audio device error", "bob");

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
