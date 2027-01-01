//! The time in which the devices of a call open and nothing runs it yet.

use super::DirectCalls;
use super::control_loop::ControlledCall;
use super::ending::{CallEnding, controlled_ending, leave_unconnected};
use crate::engine::Result;
use crate::engine::call::slot::CallId;
use crate::engine::media::EarlyCallState;
use crate::engine::media::call_audio::CallAudio;
use crate::engine::session::messages::ProtocolMessage;
use crate::engine::session::{SessionIo, SessionState};
use iroh::PublicKey;
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tracing::info;

/// How many messages of the peer a call keeps for its controller while its devices open.
/// Each can fill a frame, and the frontend may leave as many frames of chat unanswered.
const READ_AHEAD: usize = 4;

/// What became of a call while its devices opened.
pub(super) enum Opening<H: AudioHost> {
    Opened(CallAudio<H>),
    /// The call ended first.
    Over(CallEnding),
}

impl<H> DirectCalls<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Opens the devices of `call`. They can take seconds and the controller does not
    /// listen yet, so this hears what ends the call meanwhile. What else the peer wrote
    /// stays for whoever reads next.
    pub(super) async fn open_audio(
        &self,
        io: &mut SessionIo<'_>,
        call: ControlledCall,
        call_state: &EarlyCallState,
    ) -> Result<Opening<H>> {
        let state = io.state;
        // The controller hears of stream errors, and nobody needs one after it.
        let end_call = Arc::default();
        let opening = self.devices.start_call_audio(
            call.owner,
            call_state,
            Some(state),
            &end_call,
            self.events.clone(),
        );
        // The bridge codegen cannot read what `std::pin::pin!` expands to.
        tokio::pin!(opening);
        let mut read_ahead = Vec::new();
        let ended_by_peer = loop {
            select! {
                biased;

                audio = &mut opening => {
                    give_back(io, read_ahead);
                    return Ok(Opening::Opened(audio?));
                }
                _ = self.over_while_opening(call.owner, state) => {
                    give_back(io, read_ahead);
                    let ending = self.end_unconnected(io, call.owner, call.peer).await;
                    return Ok(Opening::Over(ending));
                }
                message = io.recv.next(), if read_ahead.len() < READ_AHEAD => {
                    let message = match message {
                        Ok(message) => message,
                        Err(error) => break Err(error),
                    };
                    match call.ended_by(&message, state, io.directory) {
                        Some(outcome) => break Ok(outcome),
                        None => {
                            info!(event = "call_message_read_ahead", peer.id = %call.peer);
                            read_ahead.push(message);
                        }
                    }
                }
            }
        };
        // The peer wrote what was read ahead in the call that it ended.
        info!(event = "call_ended_by_peer_while_its_audio_opened", peer.id = %call.peer);
        Ok(Opening::Over(controlled_ending(io, ended_by_peer)))
    }

    /// Resolves when the call `owner` is over before its devices have opened: by a
    /// hang-up, by the caller's withdrawal or with its session.
    async fn over_while_opening(&self, owner: CallId, state: &SessionState) {
        select! {
            _ = self.call_slot.hang_up_requested(owner) => {}
            _ = self.call_slot.withdrawal(owner) => {}
            _ = state.stop_session.cancelled() => {}
        }
    }

    /// Ends a call whose devices have not opened, as its controller would before it
    /// reports `Connected`.
    async fn end_unconnected(
        &self,
        io: &mut SessionIo<'_>,
        owner: CallId,
        peer: PublicKey,
    ) -> CallEnding {
        if self.call_slot.is_withdrawn(owner) {
            info!(event = "call_withdrawn_while_its_audio_opened", peer.id = %peer);
            return CallEnding::remote_hang_up();
        }
        info!(event = "call_over_while_its_audio_opened", peer.id = %peer);
        leave_unconnected(io, peer).await.ending()
    }
}

/// Leaves what a call read ahead of its controller to the next reader, in the order the
/// peer wrote it.
fn give_back(io: &mut SessionIo<'_>, read_ahead: Vec<ProtocolMessage>) {
    for message in read_ahead.into_iter().rev() {
        io.recv.put_back(message);
    }
}
