use crate::frontend::Hub;
use crate::protocol::Event;
use crate::runner::SharedTelepathy;
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;

pub(super) async fn join_room<H>(
    telepathy: &SharedTelepathy<H>,
    members: Vec<String>,
) -> Result<(), String>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    telepathy
        .join_room(members)
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Joins in the background. The outcome follows as an event, and `cancel_join` can end it.
pub(super) fn join_room_detached<H>(
    telepathy: &SharedTelepathy<H>,
    hub: &Hub,
    request_id: String,
    members: Vec<String>,
) where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let telepathy = Arc::clone(telepathy);
    let events = hub.event_tx.clone();
    let joins = Arc::clone(&hub.detached_joins);
    // Hold the registry lock across the spawn so the task cannot finish
    // and deregister before it is registered.
    let mut registry = joins
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let task_joins = Arc::clone(&joins);
    let task_request_id = request_id.clone();
    let task = tokio::spawn(async move {
        let result = telepathy
            .join_room(members)
            .await
            .map_err(|error| error.to_string());
        task_joins
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&task_request_id);
        let _ = events.send(Event::JoinRoomResult {
            request_id: task_request_id,
            ok: result.is_ok(),
            error: result.err(),
        });
    });
    registry.insert(request_id, task.abort_handle());
}

/// A join that waits for a parked audio call is dropped at once. The call returns later, on
/// the core's device thread.
pub(super) fn cancel_join(hub: &Hub, request_id: Option<String>) -> Result<(), String> {
    let cancelled: Vec<_> = {
        let mut joins = hub
            .detached_joins
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match request_id {
            Some(id) => joins.remove(&id).into_iter().collect(),
            None => joins.drain().map(|(_, handle)| handle).collect(),
        }
    };
    if cancelled.is_empty() {
        return Err("no join_room in flight to cancel".to_string());
    }
    for handle in cancelled {
        handle.abort();
    }
    Ok(())
}
