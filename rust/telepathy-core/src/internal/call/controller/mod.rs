//! The active direct call of a session.

use crate::internal::Result;
use crate::internal::call::chat::chat_is_within_limits;
use crate::internal::call::port::{CallInbox, OutgoingChat};
use crate::internal::call::slot::{Activation, CallId, CallSlot};
use crate::internal::directory::{DirectoryHandle, SessionRelation};
use crate::internal::error::{
    AudioStreamError, CALL_END_GENERIC, CallEndMessage, Error, ErrorKind,
};
use crate::internal::frontend_events::{ChatBacklog, FrontendEvents};
use crate::internal::media::EarlyCallState;
use crate::internal::media::audio::AudioDevices;
use crate::internal::media::call_audio::CallAudio;
use crate::internal::messages::{GoodbyeReason, ProtocolMessage, RejectReason};
use crate::internal::runtime::RuntimeIntent;
use crate::internal::session::{SessionIo, SessionState};
use crate::internal::video::call::CallVideo;
use crate::overlay::Overlay;
use crate::types::{ChatMessage, ScreenshareConfig};
use chrono::Local;
use futures_util::FutureExt;
use iroh::PublicKey;
use std::panic::{AssertUnwindSafe, resume_unwind};
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::mpsc::{Receiver, UnboundedReceiver};
use tracing::{debug, error, info, instrument, warn};

/// How many messages of the peer a call keeps for its controller while its devices open.
/// Each can fill a frame, and the frontend may leave as many frames of chat unanswered.
const READ_AHEAD: usize = 4;

/// What a direct call needs from outside its session.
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

    /// Runs the call from its activation to its end. `accepted_offer` is the peer's offer
    /// that this side answers with `HelloAck` once the call is active.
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
            if io
                .leaves_call_to_another_session(call_slot, call_state.peer, call)
                .await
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
        self.overlay.show();

        let running = self.run_direct_call(io, call_state, call, accepted_offer);
        let result = AssertUnwindSafe(running).catch_unwind().await;

        info!(event = "call_handshake_ended");
        self.overlay.hide();
        let result = result.unwrap_or_else(|panic| {
            // The manager restarts after a panic, and that leaves active calls alone.
            let notice = (CALL_END_GENERIC.to_string(), false);
            call_slot.end(call, Some(notice));
            resume_unwind(panic)
        });
        // A stopped session stays silent here. `HandshakeDispatch::SessionStopped`
        // handles it.
        let notice = match result.as_ref() {
            Ok(ending) => ending.notice.clone(),
            Err(error) if !error.is_session_stopped() => {
                Some((CallEndMessage::from_error(error).into_string(), false))
            }
            Err(_) => None,
        };
        // I/O is joined by now, so the next call can start as soon as this one is over.
        // After a lost session the caller may still send the accepted offer again on
        // another one.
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
        // The goodbye lets a peer that is still connecting leave that state.
        if let Err(error) = result.as_ref() {
            warn!(event = "call_handshake_sending_error_goodbye", ?error);
            let message = ProtocolMessage::error_goodbye(error);
            io.send.enqueue(&message)?;
        }

        result.map(|ending| ending.close)
    }

    /// Returns once the call's video and audio have stopped.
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
        let call = ControlledCall {
            owner,
            peer: call_state.peer,
            accepted_offer,
        };
        let mut audio = match self.open_audio(io, call, &call_state).await? {
            Opening::Opened(audio) => audio,
            Opening::Over(ending) => return Ok(ending),
        };
        if self.call_slot.is_withdrawn(owner) {
            info!(event = "call_withdrawn_while_its_audio_opened", peer.id = %call_state.peer);
            audio.stop().await?;
            return Ok(CallEnding::remote_hang_up());
        }
        audio.connect(io.connection);

        // Opened before the Connected callback, so that the frontend can send as soon as
        // it learns of the call.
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
            .call_controller(io, call, audio.stream_errors(), &mut chat_queue, &mut video)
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

        let ending = controlled_ending(io, outcome);

        // Video before audio: its workers share the connection, and every video
        // session reports its terminal event before the slot is released.
        video.shut_down().await;

        info!(event = "call_controller_done_notifying_stop_io");
        audio.stop().await?;
        info!(event = "call_controller_returned");
        Ok(ending)
    }

    /// Opens the devices of `call`. They can take seconds and the controller does not
    /// listen yet, so this hears what ends the call meanwhile. What else the peer wrote
    /// stays for whoever reads next.
    async fn open_audio(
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

    #[instrument(name = "call.controller", skip_all)]
    async fn call_controller(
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

    fn ending(self) -> CallEnding {
        match self {
            Self::Notify { message, remote } => {
                info!(event = "call_controller_result", remote, message = %message);
                CallEnding::notify(message, remote, CallClose::Ended)
            }
            Self::PeerLostSession { message } => {
                info!(event = "call_controller_peer_lost_session", message = %message);
                CallEnding::notify(message, true, CallClose::SessionLost)
            }
            Self::Silent => CallEnding::silent(CallClose::Ended),
            Self::Replaced => {
                let (message, remote) = session_stopped_notice();
                CallEnding::notify(message, remote, CallClose::SessionLost)
            }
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

/// The call a controller runs. `accepted_offer` is set when this side is the callee.
#[derive(Clone, Copy)]
struct ControlledCall {
    owner: CallId,
    peer: PublicKey,
    accepted_offer: Option<u64>,
}

impl ControlledCall {
    /// How `message` of the peer ends the call, if it does.
    fn ended_by(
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

/// What became of a call while its devices opened.
enum Opening<H: AudioHost> {
    Opened(CallAudio<H>),
    /// The call ended first.
    Over(CallEnding),
}

/// Leaves what a call read ahead of its controller to the next reader, in the order the
/// peer wrote it.
fn give_back(io: &mut SessionIo<'_>, read_ahead: Vec<ProtocolMessage>) {
    for message in read_ahead.into_iter().rev() {
        io.recv.put_back(message);
    }
}

/// How a call ends whose control stream gave `outcome`.
fn controlled_ending(io: &mut SessionIo<'_>, outcome: Result<CallControllerOutcome>) -> CallEnding {
    match outcome {
        Ok(outcome) => outcome.ending(),
        Err(error) => {
            error!(event = "call_controller_error", error = %error);
            // The session outlives a message it cannot read, so only a goodbye tells
            // the peer that this side has left the call.
            if !error.is_session_critical() {
                _ = io.send.enqueue(&ProtocolMessage::error_goodbye(&error));
                io.state.expect_crossing_goodbye();
            }
            CallEnding::failed(&error)
        }
    }
}

/// Tells the peer that this side leaves a call that the frontend has not seen connected,
/// and returns what the frontend hears of it.
async fn leave_unconnected(io: &mut SessionIo<'_>, peer: PublicKey) -> CallControllerOutcome {
    _ = io.send.enqueue(&ProtocolMessage::goodbye());
    io.state.expect_crossing_goodbye();
    session_teardown_outcome(io.directory, peer, io.state).await
}

/// How a call ends when a teardown signal won over the controller. The frontend hears of
/// a session that the backend removed, but not of its own hang-up. A replaced session
/// reports only a call that the caller cannot re-drive on the replacement.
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
