//! The active direct call. A negotiated session hands its control stream to
//! [`DirectCalls::call_handshake`], which activates the call slot, runs the
//! controller, tears down video and audio, releases its exact slot and only
//! then reports how the call ended.

use crate::internal::Result;
use crate::internal::call::chat::chat_is_within_limits;
use crate::internal::call::port::{CallInbox, OutgoingChat};
use crate::internal::call::slot::{Activation, CallId, CallSlot};
use crate::internal::directory::{DirectoryHandle, SessionRelation};
use crate::internal::error::{AudioStreamError, CallEndMessage, Error, ErrorKind};
use crate::internal::frontend_events::{ChatBacklog, FrontendEvents};
use crate::internal::media::EarlyCallState;
use crate::internal::media::audio::AudioDevices;
use crate::internal::messages::{GoodbyeReason, ProtocolMessage, RejectReason};
use crate::internal::runtime::RuntimeIntent;
use crate::internal::session::{SessionIo, SessionState};
use crate::internal::video::call::CallVideo;
use crate::overlay::Overlay;
use crate::types::{ChatMessage, ScreenshareConfig};
use chrono::Local;
use iroh::PublicKey;
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::mpsc::{Receiver, UnboundedReceiver};
use tracing::{debug, error, info, instrument, warn};

/// What a direct call needs from outside its session: the call slot it
/// activates and releases, the local identity for incoming chat, the audio
/// devices, the overlay, the screenshare configuration for video and the
/// frontend events. The session task that negotiated the call runs it.
pub(crate) struct DirectCalls<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    call_slot: CallSlot,
    runtime: Arc<RuntimeIntent>,
    events: FrontendEvents,
    devices: AudioDevices<H>,
    overlay: Overlay,
    screenshare_config: ScreenshareConfig,
}

impl<H> Clone for DirectCalls<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    fn clone(&self) -> Self {
        Self {
            call_slot: self.call_slot.clone(),
            runtime: Arc::clone(&self.runtime),
            events: self.events.clone(),
            devices: self.devices.clone(),
            overlay: self.overlay.clone(),
            screenshare_config: self.screenshare_config.clone(),
        }
    }
}

impl<H> DirectCalls<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(crate) fn new(
        call_slot: CallSlot,
        runtime: Arc<RuntimeIntent>,
        events: FrontendEvents,
        devices: AudioDevices<H>,
        overlay: Overlay,
        screenshare_config: ScreenshareConfig,
    ) -> Self {
        Self {
            call_slot,
            runtime,
            events,
            devices,
            overlay,
            screenshare_config,
        }
    }

    /// The early state a negotiation offers for a direct call with `peer`.
    /// `owner` is the pending slot the negotiation may release.
    pub(crate) async fn setup(
        &self,
        peer: PublicKey,
        owner: Option<CallId>,
    ) -> Result<EarlyCallState> {
        let capture = self.devices.plan_call_capture(owner).await?;
        Ok(EarlyCallState::new(peer, capture))
    }

    /// Gets everything ready for the call
    ///
    /// `accepted_offer` is the peer's offer this side accepts, which it answers with
    /// `HelloAck` once the call is active. A caller that hung up before the answer reached
    /// it withdraws that offer, and the withdrawal ends this call.
    #[instrument(
        name = "call.handshake",
        skip_all,
        fields(peer.id = %call_state.peer, call.kind = "direct")
    )]
    pub(in crate::internal) async fn call_handshake(
        &self,
        io: &mut SessionIo<'_>,
        call: CallId,
        call_state: EarlyCallState,
        accepted_offer: Option<u64>,
    ) -> Result<CallClose> {
        let state = io.state;
        let call_slot = &self.call_slot;
        let activation = io
            .directory
            .activate_call(call_state.peer, state.id, call, accepted_offer)
            .await;
        if activation == Activation::OfferWithdrawn {
            info!(event = "crossed_offer_withdrawn_before_its_answer", peer.id = %call_state.peer);
            return Ok(CallClose::OfferWithdrawn);
        }
        if activation == Activation::CallOver {
            if state.stop_session.is_cancelled()
                || !io.directory.is_current(call_state.peer, state.id).await
            {
                info!(
                    event = "call_handshake_slot_released_session_stopped",
                    peer.id = %call_state.peer
                );
                io.send.enqueue(&ProtocolMessage::Goodbye {
                    reason: GoodbyeReason::SessionStopped,
                })?;
                return Err(ErrorKind::SessionStopped.into());
            }
            // The call is over, normally because the user hung up first. Whoever ended it has
            // reported that. The peer hears of it here.
            info!(event = "call_over_before_it_started", peer.id = %call_state.peer);
            let answer = match accepted_offer {
                Some(offer_id) => ProtocolMessage::Reject {
                    offer_id,
                    reason: RejectReason::Declined,
                },
                None => {
                    state.expect_crossing_goodbye();
                    ProtocolMessage::goodbye()
                }
            };
            _ = io.send.enqueue(&answer);
            return Ok(CallClose::Ended);
        }
        // show the overlay
        self.overlay.show();

        let result = self
            .run_direct_call(io, call_state, call, accepted_offer)
            .await;

        info!(event = "call_handshake_ended");
        self.overlay.hide();
        // The session-stopped path stays silent (handled upstream as
        // `HandshakeDispatch::SessionStopped`); every other error path ends with the
        // user-facing copy here.
        let notice = match result.as_ref() {
            Ok(ending) => ending.notice.clone(),
            Err(error) if !error.is_session_stopped() => {
                Some((CallEndMessage::from_error(error).into_string(), false))
            }
            Err(_) => None,
        };
        // I/O is joined by now, so the next call can start as soon as this one is over. If only
        // the session was lost, the caller may send the offer this side accepted again on
        // another one. Until then the frontend keeps showing the call.
        match notice {
            Some(notice) => {
                let session_lost =
                    matches!(&result, Ok(ending) if ending.close == CallClose::SessionLost);
                call_slot.settle(call, state.id, session_lost, notice);
            }
            None => {
                call_slot.end(call, None);
            }
        }
        // send a goodbye message on errors and notify the frontend so the caller
        // exits the connecting state. Session-stopped is intentionally silent
        // (handled as `HandshakeDispatch::SessionStopped` upstream).
        if let Err(error) = result.as_ref() {
            warn!(event = "call_handshake_sending_error_goodbye", ?error);
            let message = ProtocolMessage::error_goodbye(error);
            io.send.enqueue(&message)?;
        }

        result.map(|ending| ending.close)
    }

    /// Runs the call's audio and controller, then stops video and audio. Returns
    /// the terminal callback to deliver once the slot is released.
    #[instrument(
        name = "call.run",
        skip_all,
        fields(
            peer.id = %call_state.peer,
            codec.enabled = call_state.codec_config().0,
            sample_rate = call_state.remote_configuration.sample_rate
        )
    )]
    async fn run_direct_call(
        &self,
        io: &mut SessionIo<'_>,
        call_state: EarlyCallState,
        owner: CallId,
        accepted_offer: Option<u64>,
    ) -> Result<CallEnding> {
        // The caller can hang up on another connection while this one still looks alive.
        if self.call_slot.is_withdrawn(owner) {
            info!(event = "call_withdrawn_before_its_answer", peer.id = %call_state.peer);
            return Ok(CallEnding::remote_hang_up());
        }
        if let Some(offer_id) = accepted_offer
            && let Err(error) = io.send.enqueue(&call_state.hello_ack(offer_id))
        {
            warn!(event = "call_answer_failed", %error);
            return Ok(CallEnding::failed(&error));
        }
        let mut audio = self
            .devices
            .start_call_audio(
                owner,
                &call_state,
                Some(io.state),
                // The controller hears of stream errors, and nobody needs one after it.
                &Arc::default(),
                self.events.clone(),
            )
            .await?;
        if self.call_slot.is_withdrawn(owner) {
            info!(event = "call_withdrawn_while_its_audio_opened", peer.id = %call_state.peer);
            audio.stop().await?;
            return Ok(CallEnding::remote_hang_up());
        }
        audio.connect(io.connection);

        // A fresh port admits this call's chat and video. Opening it before the
        // Connected callback lets the frontend send as soon as it learns of the call.
        let state = io.state;
        let CallInbox {
            chat: mut chat_queue,
            video: video_commands,
        } = state.open_call_port(owner);
        let mut video = CallVideo::new(
            &state.video,
            &self.screenshare_config,
            io.connection,
            video_commands,
        );

        info!(event = "call_controller_starting");
        let outcome = self
            .call_controller(
                io,
                ControlledCall {
                    owner,
                    peer: call_state.peer,
                    accepted_offer,
                },
                audio.stream_errors(),
                &mut chat_queue,
                &mut video,
            )
            .await;

        // Close admission before any teardown, so a request waiting on this call
        // fails at once and nothing it queued can reach a later call.
        state.close_call_port(owner);
        chat_queue.close();
        let mut dropped_chat = 0;
        while chat_queue.try_recv().is_ok() {
            dropped_chat += 1;
        }
        video.close_commands();
        if dropped_chat > 0 {
            info!(
                event = "call_chat_dropped_at_call_end",
                count = dropped_chat
            );
        }

        let ending = match outcome {
            Ok(CallControllerOutcome::Notify { message, remote }) => {
                info!(event = "call_controller_result", remote, message = %message);
                CallEnding::notify(message, remote, CallClose::Ended)
            }
            Ok(CallControllerOutcome::PeerLostSession { message }) => {
                info!(event = "call_controller_peer_lost_session", message = %message);
                CallEnding::notify(message, true, CallClose::SessionLost)
            }
            Ok(CallControllerOutcome::Silent) => CallEnding::silent(CallClose::Ended),
            Ok(CallControllerOutcome::Replaced) => {
                let (message, remote) = session_stopped_notice();
                CallEnding::notify(message, remote, CallClose::SessionLost)
            }
            Err(error) => {
                error!(event = "call_controller_error", error = %error);
                CallEnding::failed(&error)
            }
        };

        // Video before audio: its workers share the connection, and every video
        // session reports its terminal event before the slot is released.
        video.shut_down().await;

        info!(event = "call_controller_done_notifying_stop_io");
        audio.stop().await?;
        info!(event = "call_controller_returned");
        Ok(ending)
    }

    /// Controller for normal calls
    #[instrument(name = "call.controller", skip_all)]
    async fn call_controller(
        &self,
        io: &mut SessionIo<'_>,
        call: ControlledCall,
        stream_errors: &mut UnboundedReceiver<AudioStreamError>,
        chat_queue: &mut Receiver<OutgoingChat>,
        video: &mut CallVideo<'_>,
    ) -> Result<CallControllerOutcome> {
        let ControlledCall {
            owner,
            peer,
            accepted_offer,
        } = call;
        let state = io.state;
        let directory = io.directory;
        let identity = self.runtime.peer_id().await;
        let mut stream_errors_open = true;

        let call_slot = &self.call_slot;
        // A hang-up or session teardown that landed during device setup ends the
        // call before the frontend hears of it, so it never sees a `Connected`
        // that no `CallEnded` follows. Then emit the
        // same best-effort goodbye the in-loop `end_call` branch does: a local
        // hang-up ends silently, a session teardown reports the end of the call.
        if state.stop_session.is_cancelled() || !call_slot.report_connected(owner) {
            info!(
                event = "call_controller_teardown_during_connected",
                peer.id = %peer
            );
            _ = io.send.enqueue(&ProtocolMessage::goodbye());
            state.expect_crossing_goodbye();
            return Ok(session_teardown_outcome(directory, peer, state).await);
        }
        // Chat the frontend has not answered yet, bounded because a remote peer
        // controls how much arrives.
        let chat_backlog = ChatBacklog::default();

        loop {
            select! {
                biased;

                error = stream_errors.recv(), if stream_errors_open => {
                    if let Some(error) = error {
                        let message = CallEndMessage::from_stream_error(&error).into_string();
                        _ = io.send.enqueue(&ProtocolMessage::Goodbye {
                            reason: error.remote_reason(),
                        });
                        state.expect_crossing_goodbye();
                        break Ok(CallControllerOutcome::Notify { message, remote: false });
                    }
                    stream_errors_open = false;
                }
                // ends the call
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
                    // The backend tore the session down under the call (`stop_session`,
                    // identity switch, manager restart or shutdown); the frontend did not
                    // ask for this, so it must still learn that the call is over.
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
                // receives and handles messages from the callee
                result = io.recv.next() => {
                    let message: ProtocolMessage = result?;

                    match message {
                        ProtocolMessage::Goodbye { reason } => {
                            debug!(event = "call_goodbye_received", ?reason);
                            let message = CallEndMessage::from_goodbye_reason(reason).into_string();
                            break Ok(if reason.is_session_loss() {
                                CallControllerOutcome::PeerLostSession { message }
                            } else {
                                CallControllerOutcome::Notify { message, remote: true }
                            });
                        },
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
                        ProtocolMessage::Video { envelope } => {
                            if let Some(reply) = video.receive(&envelope).await {
                                io.send.enqueue(&ProtocolMessage::video(reply))?;
                            }
                        }
                        // The caller hung up while this side's HelloAck was in flight, so
                        // it withdrew the offer this call answered and never joined. End
                        // the call like a remote hang-up. The caller has already left, so
                        // no goodbye follows.
                        ProtocolMessage::Withdraw { offer_id } if Some(offer_id) == accepted_offer => {
                            info!(event = "call_offer_withdrawn", peer.id = %peer, offer.id = offer_id);
                            directory.withdraw_incoming(peer, offer_id);
                            break Ok(CallControllerOutcome::remote_hang_up());
                        }
                        // The peer answered an offer of this side's that this call does
                        // not run on. It does that only when it gave way to that offer,
                        // which drops the offer of its own that this call answers, so the
                        // peer is not in this call. That happens when the user withdrew
                        // the offer and then accepted the peer's.
                        ProtocolMessage::HelloAck { offer_id, .. } if accepted_offer.is_some() => {
                            info!(event = "call_answered_offer_was_dropped", peer.id = %peer, offer.id = offer_id);
                            state.expect_crossing_goodbye();
                            break Ok(CallControllerOutcome::remote_hang_up());
                        }
                        _ => {
                            if state.unexpected_messages.may_log() {
                                error!(event = "call_controller_unexpected_message", ?message);
                            }
                        }
                    }
                },
                // Sends this call's chat to the peer, one message at a time. A hang-up then
                // follows the message being written and drops the ones behind it.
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

enum CallControllerOutcome {
    Silent,
    Notify {
        message: String,
        remote: bool,
    },
    /// The peer's session went away under the call.
    PeerLostSession {
        message: String,
    },
    /// A collision winner replaced this session.
    Replaced,
}

impl CallControllerOutcome {
    fn remote_hang_up() -> Self {
        let message = CallEndMessage::from_goodbye_reason(GoodbyeReason::None);
        Self::Notify {
            message: message.into_string(),
            remote: true,
        }
    }
}

/// Why a direct call is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallClose {
    /// A side ended the call, or it failed.
    Ended,
    /// The session under the call went away. The caller may re-drive the call on
    /// a replacement.
    SessionLost,
    /// It never started, see [`Activation::OfferWithdrawn`].
    OfferWithdrawn,
}

/// How a call ended and what the frontend hears about it.
struct CallEnding {
    /// The end message and whether the remote side caused it. A silent ending
    /// has none.
    notice: Option<(String, bool)>,
    close: CallClose,
}

impl CallEnding {
    fn notify(message: String, remote: bool, close: CallClose) -> Self {
        Self {
            notice: Some((message, remote)),
            close,
        }
    }

    fn failed(error: &Error) -> Self {
        let message = CallEndMessage::from_error(error).into_string();
        let close = if error.is_session_critical() {
            CallClose::SessionLost
        } else {
            CallClose::Ended
        };
        Self::notify(message, false, close)
    }

    fn remote_hang_up() -> Self {
        let message = CallEndMessage::from_goodbye_reason(GoodbyeReason::None);
        Self::notify(message.into_string(), true, CallClose::Ended)
    }

    fn silent(close: CallClose) -> Self {
        Self {
            notice: None,
            close,
        }
    }
}

/// The call a controller runs: the slot snapshot it owns, its peer and, when
/// this side is the callee, the offer it answered.
#[derive(Clone, Copy)]
struct ControlledCall {
    owner: CallId,
    peer: PublicKey,
    accepted_offer: Option<u64>,
}

/// How a direct call ends when a teardown signal won over the controller. A call whose
/// session the backend removed (`stop_session` or the iteration's drain) reports `CallEnded`: the
/// frontend did not ask for it. A local hang-up stays silent because the frontend
/// initiated it. A session replaced by a collision winner reports only a call that the
/// caller cannot re-drive on the replacement.
async fn session_teardown_outcome(
    directory: &DirectoryHandle,
    peer: PublicKey,
    state: &SessionState,
) -> CallControllerOutcome {
    if !state.stop_session.is_cancelled() {
        CallControllerOutcome::Silent
    } else if directory.relation(peer, state.id).await == SessionRelation::Replaced {
        CallControllerOutcome::Replaced
    } else {
        let (message, remote) = session_stopped_notice();
        CallControllerOutcome::Notify { message, remote }
    }
}

/// What the frontend hears when a session went away under its call.
pub(crate) fn session_stopped_notice() -> (String, bool) {
    let message = CallEndMessage::from_error(&ErrorKind::SessionStopped.into());
    (message.into_string(), false)
}

#[cfg(test)]
#[cfg(feature = "native")]
mod tests;
