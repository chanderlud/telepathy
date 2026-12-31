mod collision_loser;
mod deferred_collision;
mod parked_prompt;
mod redriven_offer;
mod winning_dial;

use crate::harness::call_state_snapshot;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_core::types::CallState;
use tokio::time::sleep;

/// Waits until `call_states` ends in `Connected`, i.e. the latest call is live.
async fn wait_for_last_state_connected(call_states: &Arc<Mutex<Vec<CallState>>>, label: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let states = call_state_snapshot(call_states);
        if matches!(states.last(), Some(CallState::Connected)) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{label}'s latest call never connected: {states:?}"
        );
        sleep(Duration::from_millis(50)).await;
    }
}
