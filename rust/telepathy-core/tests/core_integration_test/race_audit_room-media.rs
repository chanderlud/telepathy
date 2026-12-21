//! Network race audit (2026-12-18): room-media scope.
//! See docs/findings/2026-12-18-network-race-audit/room-media.md

use super::common::{
    CallEndedPark, CallbackCapturingAudioHost, StreamErrorProbe, build_client_with_call_ended_park,
    call_state_snapshot, init_test_tracing, shared_relay_map, wait_for_slot_idle,
};
use iroh::SecretKey;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Duration;
use telepathy_core::types::{CallState, CodecConfig};
use tokio::time::timeout;

/// Finding `room-media-1`.
///
/// Mechanism: `RoomController::run` releases every resource in
/// `cleanup_room_controller` (room generation cleared, call slot released) and only
/// then awaits `callbacks.call_state(CallEnded)` from the controller task itself.
/// `RoomJoins::join_controllers` awaits that task, so `TelepathyHandle::shutdown`
/// waits for the frontend to answer a terminal observation it no longer has any
/// reason to wait for. In Flutter `call_state` is a Dart future, and shutdown is
/// exactly when Dart may stop answering (see
/// docs/solutions/runtime-errors/manager-stopped-callback-pins-teardown-2026-12-01.md,
/// which fixed the same shape for `ManagerState::Stopped`).
///
/// Interleaving forced by this test:
/// 1. The room input task panics on its first read, which is a terminal outcome;
///    the controller cleans up and delivers `CallEnded`, which the harness parks.
/// 2. The precondition asserts the slot is already Idle (ownership is released).
/// 3. `shutdown()` runs on its own task with the callback still parked.
///
/// Expected: shutdown completes; the parked observation holds no resource.
/// Observed on current code: shutdown stays pending until the park is released.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_room_media_shutdown_pinned_by_parked_room_call_ended() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let call_ended_park = CallEndedPark::new();
    let host = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new());
    host.panic_input.store(true, Ordering::Relaxed);
    let client = Arc::new(
        build_client_with_call_ended_park(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            host,
            call_states.clone(),
            call_ended_park.clone(),
        )
        .await,
    );

    // Step 1: a terminal room outcome whose CallEnded delivery is parked.
    timeout(Duration::from_secs(15), client.telepathy.join_room(vec![]))
        .await
        .expect("join_room must return while CallEnded is parked")
        .expect("join_room result");
    timeout(
        Duration::from_secs(15),
        call_ended_park.wait_for_call_ended(),
    )
    .await
    .expect("the controller must reach its terminal CallEnded delivery");

    // Step 2: backend ownership is fully released before the parked observation.
    wait_for_slot_idle(&client, "none").await;
    assert!(
        client.telepathy.current_room_generation().await.is_none(),
        "precondition: the room generation must already be cleared"
    );

    // Step 3: shutdown must not wait for the parked observation.
    let shutdown = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.shutdown().await })
    };
    let outcome = timeout(Duration::from_secs(8), shutdown).await;
    let pinned = outcome.is_err();
    // Let the parked callback finish so the test can tear down either way.
    call_ended_park.release();
    if let Ok(joined) = outcome {
        let _ = joined;
    }
    assert!(
        !pinned,
        "room-media-1: shutdown() must complete while a room controller is parked in its \
         terminal CallEnded delivery (slot already Idle and room generation cleared); \
         observed: shutdown still pending after 8 s until the callback was released"
    );
    // The harness records a parked callback only once it is released and the
    // delivery task resumes, so wait (bounded) for the record to show up.
    let recorded = timeout(Duration::from_secs(5), async {
        loop {
            if call_state_snapshot(&call_states)
                .iter()
                .any(|state| matches!(state, CallState::CallEnded(_, _)))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        recorded.is_ok(),
        "sanity: the parked observation was the terminal CallEnded; states={:?}",
        call_state_snapshot(&call_states)
    );
}
