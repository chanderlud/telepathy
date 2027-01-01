//! The active direct call of a session.
mod control_loop;
mod ending;
mod opening;

pub(crate) use ending::{CallClose, session_stopped_notice};

use crate::engine::Result;
use crate::engine::call::port::CallInbox;
use crate::engine::call::slot::{Activation, CallId, CallSlot};
use crate::engine::error::{CALL_END_GENERIC, CallEndMessage, ErrorKind};
use crate::engine::frontend_events::FrontendEvents;
use crate::engine::media::EarlyCallState;
use crate::engine::media::devices::AudioDevices;
use crate::engine::runtime::RuntimeIntent;
use crate::engine::session::SessionIo;
use crate::engine::session::messages::{GoodbyeReason, ProtocolMessage, RejectReason};
use crate::engine::video::call::CallVideo;
use crate::overlay::Overlay;
use crate::types::ScreenshareConfig;
use control_loop::ControlledCall;
use ending::{CallEnding, controlled_ending};
use futures_util::FutureExt;
use iroh::PublicKey;
use opening::Opening;
use std::panic::{AssertUnwindSafe, resume_unwind};
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use tracing::{info, instrument, warn};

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
    pub(in crate::engine) async fn call_handshake(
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
            announced: call_state.capture.codec_options(),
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
}

#[cfg(test)]
#[cfg(feature = "native")]
mod tests;
