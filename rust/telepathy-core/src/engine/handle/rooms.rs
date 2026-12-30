use super::TelepathyHandle;
use crate::engine::Result;
use crate::engine::runtime::RuntimeReadiness;
use telepathy_audio::devices::AudioHost;
use tokio_util::sync::CancellationToken;

impl<H> TelepathyHandle<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub async fn join_room(&self, member_strings: Vec<String>) -> Result<Option<u32>> {
        self.join_room_with_operation(member_strings, &CancellationToken::new())
            .await
    }

    /// Joins a room and observes cancellation for this operation. Returns the id of the room
    /// call, or nothing when the operation was cancelled first.
    pub async fn join_room_with_operation(
        &self,
        member_strings: Vec<String>,
        operation: &CancellationToken,
    ) -> Result<Option<u32>> {
        if operation.is_cancelled() {
            return Ok(None);
        }
        if matches!(
            self.runtime
                .await_runtime_applied(None, Some(operation))
                .await?,
            RuntimeReadiness::Cancelled
        ) || operation.is_cancelled()
        {
            return Ok(None);
        }

        self.room_joins.join(member_strings, operation).await
    }
}
