//! What happens in a running call, one event at a time.

use super::DirectCalls;
use super::ending::{CallControllerOutcome, leave_unconnected, session_teardown_outcome};
use crate::engine::Result;
use crate::engine::call::chat::chat_is_within_limits;
use crate::engine::call::port::OutgoingChat;
use crate::engine::call::slot::CallId;
use crate::engine::directory::DirectoryHandle;
use crate::engine::error::{AudioStreamError, CallEndMessage, ErrorKind};
use crate::engine::frontend_events::ChatBacklog;
use crate::engine::media::CodecOptions;
use crate::engine::session::messages::{AudioHeader, ProtocolMessage};
use crate::engine::session::{SessionIo, SessionState};
use crate::engine::video::call::CallVideo;
use crate::types::ChatMessage;
use chrono::Local;
use iroh::PublicKey;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::mpsc::{Receiver, UnboundedReceiver};
use tracing::{debug, error, info, instrument, warn};

/// The call a controller runs. `accepted_offer` is set when this side is the callee.
#[derive(Clone, Copy)]
pub(super) struct ControlledCall {
    pub(super) owner: CallId,
    pub(super) peer: PublicKey,
    pub(super) announced: CodecOptions,
    pub(super) accepted_offer: Option<u64>,
}

impl ControlledCall {
    /// How `message` of the peer ends the call, if it does.
    pub(super) fn ended_by(
        self,
        message: &ProtocolMessage,
        state: &SessionState,
        directory: &DirectoryHandle,
    ) -> Option<CallControllerOutcome> {
        let peer = self.peer;
        match *message {
            ProtocolMessage::Goodbye { reason } => {
                debug!(event = "call_goodbye_received", ?reason);
                let message = CallEndMessage::from_goodbye_reason(reason).into_string();
                Some(if reason.is_session_loss() {
                    CallControllerOutcome::PeerLostSession { message }
                } else {
                    CallControllerOutcome::Notify {
                        message,
                        remote: true,
                    }
                })
            }
            // The caller hung up while this side's HelloAck was in flight and never joined
            // the call. It has already left, so no goodbye follows.
            ProtocolMessage::Withdraw { offer_id } if Some(offer_id) == self.accepted_offer => {
                info!(event = "call_offer_withdrawn", peer.id = %peer, offer.id = offer_id);
                directory.withdraw_incoming(peer, offer_id);
                Some(CallControllerOutcome::remote_hang_up())
            }
            // The peer answers this side's offer only after dropping its own, which this
            // call answers, so it is not in this call. That happens when the user withdrew
            // the offer and then accepted the peer's.
            ProtocolMessage::HelloAck { offer_id, .. } if self.accepted_offer.is_some() => {
                info!(event = "call_answered_offer_was_dropped", peer.id = %peer, offer.id = offer_id);
                state.expect_crossing_goodbye();
                Some(CallControllerOutcome::remote_hang_up())
            }
            _ => None,
        }
    }
}

impl<H> DirectCalls<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    #[instrument(name = "call.controller", skip_all)]
    pub(super) async fn call_controller(
        &self,
        io: &mut SessionIo<'_>,
        call: ControlledCall,
        stream_errors: &mut UnboundedReceiver<AudioStreamError>,
        chat_queue: &mut Receiver<OutgoingChat>,
        video: &mut CallVideo<'_>,
    ) -> Result<CallControllerOutcome> {
        let ControlledCall { owner, peer, .. } = call;
        let state = io.state;
        let directory = io.directory;
        let identity = self.runtime.peer_id().await;
        let mut stream_errors_open = true;
        let controls = &self.devices.controls;
        let mut changes = controls.codec_changes();
        let mut announced = call.announced;

        let call_slot = &self.call_slot;
        // A hang-up or teardown during device setup ends the call before the frontend
        // hears of it, so that it never sees a `Connected` that no `CallEnded` follows.
        if state.stop_session.is_cancelled() || !call_slot.report_connected(owner) {
            info!(
                event = "call_controller_teardown_during_connected",
                peer.id = %peer
            );
            return Ok(leave_unconnected(io, peer).await);
        }
        // Chat the frontend has not answered yet, bounded because a remote peer
        // controls how much arrives.
        let chat_backlog = ChatBacklog::default();

        loop {
            select! {
                biased;

                error = stream_errors.recv(), if stream_errors_open => {
                    if let Some(error) = error {
                        if error.is_retired() { continue; }
                        let message = CallEndMessage::from_stream_error(&error).into_string();
                        _ = io.send.enqueue(&ProtocolMessage::Goodbye {
                            reason: error.remote_reason(),
                        });
                        state.expect_crossing_goodbye();
                        break Ok(CallControllerOutcome::Notify { message, remote: false });
                    }
                    stream_errors_open = false;
                }
                _ = call_slot.hang_up_requested(owner) => {
                    io.send.enqueue(&ProtocolMessage::goodbye())?;
                    state.expect_crossing_goodbye();
                    break Ok(CallControllerOutcome::Silent);
                },
                // The caller hung up on another connection, and this one may stay silent.
                _ = call_slot.withdrawal(owner) => {
                    info!(event = "call_offer_withdrawn_elsewhere", peer.id = %peer);
                    break Ok(CallControllerOutcome::remote_hang_up());
                }
                _ = state.stop_session.cancelled() => {
                    // The frontend did not ask for this teardown, so it must learn that
                    // the call is over.
                    info!(event = "call_controller_session_stopped", peer.id = %peer);
                    _ = io.send.enqueue(&ProtocolMessage::goodbye());
                    break Ok(session_teardown_outcome(directory, peer, state).await);
                }
                // The frontend stopped answering chat deliveries. End the call like a
                // hang-up so its resources are released, and tell both sides why.
                _ = chat_backlog.overflowed() => {
                    let error = ErrorKind::FrontendUnresponsive.into();
                    error!(event = "call_controller_frontend_unresponsive", peer.id = %peer);
                    _ = io.send.enqueue(&ProtocolMessage::error_goodbye(&error));
                    state.expect_crossing_goodbye();
                    let message = CallEndMessage::from_error(&error).into_string();
                    break Ok(CallControllerOutcome::Notify { message, remote: false });
                }
                action = video.next_action() => {
                    if call_slot.is_current(owner) {
                        video.apply(action, peer, io.send).await?;
                    }
                }
                Ok(()) = changes.changed() => {
                    let codec = controls.codec_config();
                    let local = (codec.enabled, codec.vbr, codec.residual_bits);
                    if local != announced {
                        io.send.enqueue(&ProtocolMessage::AudioConfig {
                            codec_enabled: codec.enabled,
                            vbr: codec.vbr,
                            residual_bits: codec.residual_bits.into(),
                        })?;
                        announced = local;
                    }
                }
                result = io.recv.next() => {
                    let message: ProtocolMessage = result?;
                    if let Some(outcome) = call.ended_by(&message, state, directory) {
                        break Ok(outcome);
                    }
                    match message {
                        // A peer that does not limit what it sends loses that message
                        // and keeps its call.
                        ProtocolMessage::Chat { text, attachments }
                            if !chat_is_within_limits(&text, &attachments) =>
                        {
                            if state.unexpected_messages.may_log() {
                                let longest_name = attachments.iter().map(|attachment| attachment.name.len()).max();
                                warn!(
                                    event = "call_chat_over_limits",
                                    peer.id = %peer,
                                    text_bytes = text.len(),
                                    attachments = attachments.len(),
                                    longest_name_bytes = longest_name
                                );
                            }
                        }
                        ProtocolMessage::Chat { text, attachments } => {
                            self.events.chat(&chat_backlog, owner, peer, ChatMessage {
                                text,
                                receiver: identity,
                                timestamp: Local::now(),
                                attachments,
                            });
                        }
                        ProtocolMessage::AudioConfig { codec_enabled, vbr, residual_bits }
                            if AudioHeader::accepts_bits(residual_bits) => {
                            controls.peer_codec(owner, (codec_enabled, vbr, residual_bits as f32));
                        }
                        ProtocolMessage::Video { envelope } => {
                            if let Some(reply) = video.receive(&envelope).await {
                                io.send.enqueue(&ProtocolMessage::video(reply))?;
                            }
                        }
                        _ => {
                            if state.unexpected_messages.may_log() {
                                error!(event = "call_controller_unexpected_message", ?message);
                            }
                        }
                    }
                },
                // One message at a time, so that a hang-up follows the message being
                // written and drops the ones behind it.
                Some(chat) = async {
                    io.send.drained().await;
                    chat_queue.recv().await
                } => {
                    io.send.enqueue(&chat.into_message())?;
                },
            }
        }
    }
}
