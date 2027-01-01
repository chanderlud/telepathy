use crate::harness::{
    CallbackCapturingAudioHost, CallbackSpec, DEFAULT_SAMPLE_RATE, ManagerLifecycle,
    OutputOpenGate, StreamErrorProbe, TwoClientShutdownGuard, build_client, build_client_with,
    call_state_snapshot, init_test_tracing, log_lines_containing, shared_relay_map,
    sorted_room_members, wait_for_log_line, wait_for_log_line_count, wait_for_room_join_count,
    wait_for_sessions, wait_for_slot_idle, wait_for_slot_room_call,
};
use iroh::SecretKey;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact};

/// Bob's microphone closes slowly, which keeps his room controller in its teardown. His
/// first shutdown is dropped while it joins the controller, as a frontend does when it
/// times out. The retried one must still wait for the controller.
#[tokio::test(flavor = "multi_thread")]
async fn retried_shutdown_still_joins_a_room_controller_a_cancelled_shutdown_was_joining() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("Ifeoma Nwachukwu".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("Søren Kierkegaard".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_b = contact_b.get_peer_id().to_string();
    let members = sorted_room_members(&contact_a, &contact_b);

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let microphone_b = OutputOpenGate::default();
    // Closes the device if an assertion fails, so the shutdown guard can finish.
    struct ReleaseOnDrop(OutputOpenGate);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.0.release();
        }
    }
    let _release_gate = ReleaseOnDrop(microphone_b.clone());
    let client_a = build_client(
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
        call_states_a.clone(),
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
            .with_input_close_gate(microphone_b.clone()),
        call_states_b.clone(),
    )
    .await;
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };
    // Declared after the guard so it drops first: the microphone closes before the
    // guard's shutdown waits on the controller.
    let _release_gate = _release_gate;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    let (join_a, join_b) = tokio::join!(
        client_a.telepathy.join_room(members.clone()),
        client_b.telepathy.join_room(members),
    );
    join_a.expect("alice should join the room");
    join_b.expect("bob should join the room");
    wait_for_room_join_count(&call_states_a, &peer_b, 1).await;

    // Bob's first shutdown reaches the controller join and is dropped there.
    let joins_before = log_lines_containing(&["shutdown_joining_room_controllers"]).len();
    // Boxed: the shutdown future is deep enough to overflow the query depth
    // limit when nested inside `select!`.
    let first = Box::pin(client_b.telepathy.shutdown());
    tokio::select! {
        () = first => {
            panic!("precondition: bob's shutdown waits for his room controller to close the microphone")
        }
        () = wait_for_log_line_count(
            &["shutdown_joining_room_controllers"],
            joins_before + 1,
            "bob's shutdown must reach the room controller join",
        ) => {}
    }
    let closing = microphone_b.clone();
    tokio::task::spawn_blocking(move || closing.wait_until_entered())
        .await
        .unwrap();

    let mut retried = Box::pin(client_b.telepathy.shutdown());
    let early = tokio::time::timeout(Duration::from_secs(1), &mut retried).await;
    assert!(
        early.is_err(),
        "BUG: a retried shutdown returned while the room controller that the cancelled \
         shutdown was joining still closed its microphone; bob's call slot is {:?}",
        client_b.telepathy.call_slot().current()
    );

    microphone_b.release();
    tokio::time::timeout(Duration::from_secs(15), &mut retried)
        .await
        .expect("the retried shutdown returns once bob's room controller has finished");
    assert_eq!(
        client_b.telepathy.call_slot().current(),
        CallSlotState::Idle,
        "the retried shutdown must return only after bob's room controller released the slot"
    );

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
}

/// The frontend shows a room until it hears that it has ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_that_ends_with_its_manager_lifetime_is_reported() {
    init_test_tracing();
    let states = Arc::new(Mutex::new(Vec::new()));
    let key = SecretKey::generate();
    let members = [key.public(), SecretKey::generate().public()];
    let client = build_client_with(
        shared_relay_map(),
        key,
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        states.clone(),
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        },
    )
    .await;
    client
        .telepathy
        .join_room(members.map(|member| member.to_string()).to_vec())
        .await
        .unwrap();
    wait_for_slot_room_call(&client, "the room is joined").await;

    client
        .telepathy
        .set_identity(&SecretKey::generate().to_bytes(), vec![], vec![])
        .await
        .unwrap();

    wait_for_slot_idle(&client, "the room ends with the lifetime").await;
    client.telepathy.shutdown().await;
    let ended = call_state_snapshot(&states)
        .iter()
        .filter(|state| matches!(state, CallState::CallEnded(..)))
        .count();
    assert_eq!(ended, 1, "the room is reported once");
}

/// The room's controller still closes the microphone while the manager lifetime that ended
/// it, the next one and the shutdown each end the room.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_that_closes_slowly_reports_its_end_once_at_shutdown() {
    init_test_tracing();
    let states = Arc::new(Mutex::new(Vec::new()));
    let key = SecretKey::generate();
    let members = [key.public(), SecretKey::generate().public()];
    let microphone = OutputOpenGate::default();
    let client = Arc::new(
        build_client_with(
            shared_relay_map(),
            key,
            vec![],
            &CodecConfig::new(true, true, 5.0),
            CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
                .with_input_close_gate(microphone.clone()),
            states.clone(),
            CallbackSpec {
                lifecycle: ManagerLifecycle::Restartable,
                ..Default::default()
            },
        )
        .await,
    );
    client
        .telepathy
        .join_room(members.map(|member| member.to_string()).to_vec())
        .await
        .unwrap();

    client
        .telepathy
        .set_identity(&SecretKey::generate().to_bytes(), vec![], vec![])
        .await
        .unwrap();
    let closing = microphone.clone();
    tokio::task::spawn_blocking(move || closing.wait_until_entered())
        .await
        .unwrap();
    let shutdown = tokio::spawn({
        let client = Arc::clone(&client);
        async move { client.telepathy.shutdown().await }
    });
    wait_for_log_line(
        &["shutdown_joining_room_controllers"],
        "the shutdown waits for the room",
    )
    .await;
    let ended = |state: &CallState| matches!(state, CallState::CallEnded(..));
    let early = call_state_snapshot(&states).iter().any(ended);
    microphone.release();
    shutdown.await.unwrap();

    assert!(!early, "the room still closes its microphone");
    let reports = call_state_snapshot(&states)
        .into_iter()
        .filter(ended)
        .count();
    assert_eq!(reports, 1);
}
