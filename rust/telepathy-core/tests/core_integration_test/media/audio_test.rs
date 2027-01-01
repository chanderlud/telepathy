use crate::harness::{
    CallbackCapturingAudioHost, CallbackSpec, DeviceSelectionOperation, DeviceSelectionProbe,
    InputSampleRateGate, MOCK_DEVICE_ID, ManagerLifecycle, STALE_OUTPUT_DEVICE_ID,
    StreamErrorProbe, assert_call_slot_idle, build_client, build_client_with, call_state_snapshot,
    init_test_tracing, observe, shared_relay_map, simulated_device_changed,
    simulated_realtime_denied, simulated_stream_error, simulated_xrun, stream_error_scenario,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::CpalError;
use telepathy_core::engine::error::{Error, ErrorKind};
use telepathy_core::types::{CallState, CodecConfig, Contact};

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
async fn audio_test_input_realtime_denied_keeps_stream_running() {
    audio_test_stream_diagnostic_keeps_stream_running(true, simulated_realtime_denied()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_test_output_realtime_denied_keeps_stream_running() {
    audio_test_stream_diagnostic_keeps_stream_running(false, simulated_realtime_denied()).await;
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
async fn audio_test_input_device_change_keeps_stream_running() {
    audio_test_stream_diagnostic_keeps_stream_running(true, simulated_device_changed()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_test_output_device_change_keeps_stream_running() {
    audio_test_stream_diagnostic_keeps_stream_running(false, simulated_device_changed()).await;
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

#[tokio::test(flavor = "multi_thread")]
async fn stale_output_device_fails_audio_test_and_allows_retry() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(false, false, 5.0);
    let key = SecretKey::generate();
    let contact = Contact::new(
        "stale-output-audio-test".to_string(),
        key.public().to_string(),
    )
    .expect("contact invalid");
    let device_probe = DeviceSelectionProbe::default();
    let client = build_client_with(
        relay_map,
        key,
        vec![contact],
        &codec_config,
        CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
            .with_device_selection_probe(device_probe.clone()),
        Arc::new(Mutex::new(Vec::new())),
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        },
    )
    .await;

    client
        .telepathy
        .set_output_device(Some(STALE_OUTPUT_DEVICE_ID.to_string()))
        .await
        .unwrap();
    let error = client
        .telepathy
        .audio_test()
        .await
        .expect_err("stale output must fail audio-test stream setup");
    assert!(
        error.to_string().contains(STALE_OUTPUT_DEVICE_ID),
        "audio test should preserve stale output lookup error; error={error}"
    );
    assert_call_slot_idle(
        &client,
        "stale output audio test must release audio-test ownership",
    );
    device_probe.assert_no_default_attempt(DeviceSelectionOperation::OpenOutput);

    client
        .telepathy
        .set_output_device(Some(MOCK_DEVICE_ID.to_string()))
        .await
        .unwrap();
    let (retry, ()) = tokio::join!(client.telepathy.audio_test(), async {
        device_probe
            .wait_for(DeviceSelectionOperation::OpenOutput, MOCK_DEVICE_ID, 1)
            .await;
        client.telepathy.end_call().await;
    });
    retry.expect("valid output audio-test retry should acquire released ownership");
    assert_call_slot_idle(&client, "valid audio-test retry should clean up ownership");

    client.telepathy.shutdown().await;
}
