use crate::harness::ClientHarness;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use telepathy_core::engine::call::slot::{CallSlotSnapshot, CallSlotState};
use tokio::time::sleep;

pub(super) fn call_slot<H>(client: &ClientHarness<H>) -> CallSlotSnapshot
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    client.telepathy.call_slot().snapshot()
}

pub(super) async fn wait_for_slot_idle<H>(
    client: &ClientHarness<H>,
    bound: Duration,
) -> Option<CallSlotSnapshot>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        let snapshot = call_slot(client);
        if snapshot.state == CallSlotState::Idle {
            return Some(snapshot);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        sleep(Duration::from_millis(10)).await;
    }
}
