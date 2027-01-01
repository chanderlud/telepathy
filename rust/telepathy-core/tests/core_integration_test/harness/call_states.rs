use crate::harness::client::ClientHarness;
use iroh::PublicKey;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::CallState;
use tokio::sync::Notify;
use tokio::time::{interval, sleep};

pub(crate) fn call_state_snapshot(call_states: &Arc<Mutex<Vec<CallState>>>) -> Vec<CallState> {
    call_states.lock().unwrap().clone()
}

pub(crate) fn assert_call_slot_idle<H>(client: &ClientHarness<H>, message: &str)
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let snapshot = client.telepathy.call_slot().snapshot();
    assert_eq!(snapshot.state, CallSlotState::Idle, "{message}");
}

pub(crate) async fn wait_for_call_ended_contains(
    call_states: &Arc<Mutex<Vec<CallState>>>,
    expected_message: &str,
    expected_remote: bool,
    label: &str,
) {
    let mut poll = interval(Duration::from_millis(100));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        poll.tick().await;
        let states = call_state_snapshot(call_states);
        if states.iter().any(|state| {
            matches!(
                state,
                CallState::CallEnded(message, remote)
                    if *remote == expected_remote && message.contains(expected_message)
            )
        }) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {label} CallEnded containing '{expected_message}' with remote={expected_remote}; states were {states:?}"
        );
    }
}

pub(crate) fn assert_no_call_ended_contains(
    call_states: &Arc<Mutex<Vec<CallState>>>,
    unexpected_message: &str,
    label: &str,
) {
    let states = call_state_snapshot(call_states);
    assert!(
        !states.iter().any(|state| {
            matches!(
                state,
                CallState::CallEnded(message, _) if message.contains(unexpected_message)
            )
        }),
        "{label} should not observe raw stream error text '{unexpected_message}'; states were {states:?}"
    );
}

pub(super) async fn wait_for_counter(
    counter: &AtomicUsize,
    notify: &Notify,
    expected: usize,
    label: &str,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if counter.load(Relaxed) >= expected {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {label} count to reach {expected}, got {}",
            counter.load(Relaxed)
        );
        tokio::select! {
            _ = notify.notified() => {}
            _ = sleep(Duration::from_millis(100)) => {}
        }
    }
}

pub(crate) async fn wait_for_connected(call_states: &Arc<Mutex<Vec<CallState>>>, label: &str) {
    let mut poll = interval(Duration::from_millis(100));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        poll.tick().await;
        let states = call_state_snapshot(call_states);
        if states
            .iter()
            .any(|state| matches!(state, CallState::Connected))
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {label} call state to connect; states were {states:?}"
        );
    }
}

/// `is_active` is set by the first `Connected` status.
pub(crate) async fn wait_for_active_transport<H>(client: &ClientHarness<H>, label: &str)
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let mut poll = interval(Duration::from_millis(100));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        poll.tick().await;
        if client.is_active.load(Relaxed) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {label} transport to become active; \
             is_active stayed false for 60s"
        );
    }
}

pub(crate) fn assert_no_busy_end(states: &[CallState], label: &str) {
    assert!(
        !states.iter().any(|state| matches!(
            state,
            CallState::CallEnded(reason, true) if reason == "A call is already active"
        )),
        "{label} observed busy call end: {states:?}"
    );
}

pub(crate) fn assert_no_call_ended_before_connected(states: &[CallState], label: &str) {
    let connected_index = states
        .iter()
        .position(|state| matches!(state, CallState::Connected))
        .unwrap_or_else(|| panic!("{label} never connected: {states:?}"));
    assert!(
        !states[..connected_index]
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(_, _))),
        "{label} observed CallEnded before Connected: {states:?}"
    );
}

pub(crate) async fn wait_for_slot_idle<H>(client: &ClientHarness<H>, peer: &str)
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let mut poll = interval(Duration::from_millis(50));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        poll.tick().await;
        let snapshot = client.telepathy.call_slot().snapshot();
        if snapshot.state == CallSlotState::Idle {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for call slot to become Idle for peer {peer}; last snapshot={snapshot:?}"
        );
    }
}

/// A `start_call` latched on a session during a room must not start a call after it.
pub(crate) async fn assert_slot_remains_outside_direct_call_states<H>(
    client: &ClientHarness<H>,
    peer: &PublicKey,
    label: &str,
    window: Duration,
) where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let mut poll = interval(Duration::from_millis(20));
    let deadline = tokio::time::Instant::now() + window;
    loop {
        poll.tick().await;
        let snapshot = client.telepathy.call_slot().snapshot();
        assert!(
            !(snapshot.direct_peer == Some(*peer)
                && matches!(
                    snapshot.state,
                    CallSlotState::PendingOutgoing | CallSlotState::ActiveDirect
                )),
            "{label}: slot entered {:?} for former room peer after end_call; \
             a stale SessionState::start_call permit survived the room teardown. \
             snapshot={snapshot:?}",
            snapshot.state
        );
        if tokio::time::Instant::now() >= deadline {
            return;
        }
    }
}

pub(crate) async fn wait_for_slot_room_call<H>(client: &ClientHarness<H>, label: &str)
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let mut poll = interval(Duration::from_millis(50));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        poll.tick().await;
        let snapshot = client.telepathy.call_slot().snapshot();
        if snapshot.state == CallSlotState::RoomCall {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for call slot to reach RoomCall for {label}; last snapshot={snapshot:?}"
        );
    }
}
