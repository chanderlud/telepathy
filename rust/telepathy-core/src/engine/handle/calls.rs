//! Direct calls and their chat. A hang-up also ends a room and an audio test.

use super::TelepathyHandle;
use crate::engine::Result;
use crate::engine::call::slot::{CallId, CallSlotSnapshot, CallSlotState};
use crate::engine::directory::CallStart;
use crate::engine::error::ErrorKind;
use crate::engine::runtime::{ReadyRuntime, RuntimeReadiness};
use crate::engine::session::messages::Attachment;
use crate::types::{ChatMessage, Contact};
use chrono::Local;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

/// Bounds how long `TelepathyHandle::end_call` waits for the call slot, so that a stuck
/// controller cannot hang the public API.
const END_CALL_SLOT_RELEASE_TIMEOUT: Duration = Duration::from_secs(5);

impl<H> TelepathyHandle<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// The user's answer to an open accept prompt. Returns false when the offer
    /// behind it has already ended, in which case there is no call to show.
    pub fn answer_call(&self, prompt_id: u32, accept: bool) -> bool {
        self.call_slot.answer(CallId(prompt_id), accept)
    }

    /// Starts a call through an existing session and returns its id.
    pub async fn start_call(&self, contact: &Contact) -> Result<Option<u32>> {
        self.start_call_with_operation(contact, &CancellationToken::new())
            .await
    }

    /// Starts a call unless `operation` is cancelled first, which returns `None`. Once
    /// the directory turn that starts the call has run, `operation` no longer ends it.
    pub async fn start_call_with_operation(
        &self,
        contact: &Contact,
        operation: &CancellationToken,
    ) -> Result<Option<u32>> {
        if operation.is_cancelled() {
            return Ok(None);
        }
        // After shutdown nothing can become callable. A readiness wait that shutdown
        // interrupts reports RuntimeManagerStopped instead.
        if self.runtime.stop_manager.is_cancelled() {
            return Err(ErrorKind::NoSessionForContact.into());
        }
        let RuntimeReadiness::Ready(ReadyRuntime { directory, .. }) = self
            .runtime
            .await_runtime_applied(None, Some(operation))
            .await?
        else {
            return Ok(None);
        };
        if operation.is_cancelled() {
            return Ok(None);
        }

        // The web build opens the microphone before the directory turn, so a start that
        // the slot obviously refuses must not open it.
        #[cfg(target_family = "wasm")]
        {
            let snapshot = self.call_slot.snapshot();
            let compatible = snapshot.state == CallSlotState::Idle
                || (matches!(
                    snapshot.state,
                    CallSlotState::PendingIncoming | CallSlotState::PendingOutgoing
                ) && snapshot.direct_peer == Some(contact.peer_id));
            if !compatible {
                return Err(ErrorKind::CallAlreadyActive.into());
            }
        }
        // The user can cancel while the browser still asks for the microphone.
        let input = tokio::select! {
            biased;
            _ = operation.cancelled() => return Ok(None),
            input = self.devices.stage_call_input() => input?,
        };

        loop {
            match directory
                .start_call(contact.peer_id, operation.clone(), input.clone())
                .await
            {
                CallStart::Cancelled => return Ok(None),
                CallStart::NoSession => {
                    if operation.is_cancelled() {
                        return Ok(None);
                    }
                    return Err(ErrorKind::NoSessionForContact.into());
                }
                // An attempt can still publish a session. The view was subscribed in
                // the same turn as this decision, so no publication is missed.
                CallStart::Wait(mut changes) => {
                    tokio::select! {
                        biased;
                        _ = operation.cancelled() => return Ok(None),
                        _ = changes.changed() => {}
                    }
                }
                CallStart::Busy => return Err(ErrorKind::CallAlreadyActive.into()),
                // A session already owns an outgoing call to this peer.
                CallStart::InProgress(call) | CallStart::Started(call) => {
                    return Ok(Some(call.0));
                }
            }
        }
    }

    /// Ends the call or room `call_id`. One that is over already is left alone, and so is a
    /// newer one.
    pub async fn end_call_with_id(&self, call_id: u32) {
        let owner = self.call_slot.snapshot();
        if owner.generation == call_id && owner.state != CallSlotState::Idle {
            self.end_owner(owner).await;
        } else {
            debug!(event = "end_call_skipped_not_current", call_id, current = ?owner);
        }
    }

    /// Ends the current audio test, room or call.
    pub async fn end_call(&self) {
        self.end_owner(self.call_slot.snapshot()).await;
    }

    async fn end_owner(&self, owner: CallSlotSnapshot) {
        // An audio test can be ended from its request on, including while it
        // waits for the runtime and has not taken the slot yet.
        let audio_test = matches!(owner.state, CallSlotState::Idle | CallSlotState::AudioTest)
            && self.audio.end_audio_test();
        if audio_test {
            debug!("ending audio test");
            if owner.state == CallSlotState::Idle {
                return;
            }
        } else if owner.state == CallSlotState::Idle {
            warn!("end_call failed to end anything");
            return;
        } else if owner.state == CallSlotState::RoomCall && self.rooms.end_call(owner.id()).await {
            debug!("ending room");
        } else if owner.direct_peer.is_some() {
            debug!("ending call");
            self.hang_up(owner.id());
        } else {
            warn!("end_call failed to end anything");
            return;
        }
        self.await_release(owner.id()).await;
    }

    pub(super) fn hang_up(&self, call: CallId) {
        self.call_slot.hang_up(call, |peer, offer_id| {
            self.directories.record_withdrawn_offer(peer, offer_id);
        });
    }

    /// Waits until `call` has left the slot. A stuck controller would keep the slot busy
    /// forever, so this gives up after a while and lets it finish in the background.
    pub(super) async fn await_release(&self, call: CallId) {
        if timeout(
            END_CALL_SLOT_RELEASE_TIMEOUT,
            self.call_slot.wait_until_over(call),
        )
        .await
        .is_err()
        {
            error!(
                event = "end_call_slot_release_timeout",
                owner = ?call,
                current = ?self.call_slot.snapshot(),
                "end_call timed out waiting for call slot release; \
                 returning without confirmation",
            );
        }
    }

    pub fn build_chat(
        &self,
        contact: &Contact,
        text: String,
        attachments: Vec<(String, Vec<u8>)>,
    ) -> ChatMessage {
        ChatMessage {
            text,
            receiver: contact.peer_id,
            timestamp: Local::now(),
            attachments: attachments
                .into_iter()
                .map(|(name, data)| Attachment { name, data })
                .collect(),
        }
    }

    /// Sends a chat message to the peer of the active direct call. Fails with
    /// [`ErrorKind::NoActiveCall`] without a live call with the receiver, also when the
    /// call ends while the send waits for capacity.
    pub async fn send_chat(&self, message: &mut ChatMessage) -> Result<()> {
        self.call_ports.send_chat(message).await
    }
}
