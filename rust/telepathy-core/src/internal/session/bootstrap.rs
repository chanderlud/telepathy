//! Session bootstrap: admission into the iteration's directory, deferred
//! collision candidates, the control stream and retirement.

use super::idle::ringtone_is_within_limit;
use crate::internal::call::slot::CallSlotState;
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::directory::collision::should_keep_new_session;
use crate::internal::directory::{
    Admission, DirectoryHandle, InFlightDial, IncomingCandidateLease, Retirement, StatusDecision,
};
use crate::internal::error::{CallEndMessage, peer_goodbye_reason_message};
use crate::internal::messages::{GoodbyeReason, ProtocolMessage};
use crate::internal::runtime::spawn_task;
use crate::internal::session::Sessions;
use crate::internal::session::{SessionState, read_message, write_message};
use crate::internal::video::call::session_video;
use crate::internal::{Result, SESSION_MAX_FRAME_LENGTH};
use crate::types::{CallState, Contact, SessionStatus};
use iroh::PublicKey;
use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt};
use std::collections::VecDeque;
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
use tokio_util::sync::CancellationToken;
use tracing::{Span, debug, error, field, info, instrument, warn};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

impl<C, H> Sessions<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Entry point to a session that sets up state and spawns session outer
    #[instrument(name = "session.init", skip_all, fields(peer.id = %peer, session.id = field::Empty))]
    #[allow(clippy::too_many_arguments)]
    pub(in crate::internal) async fn initialize_session(
        &self,
        peer: PublicKey,
        connection: Connection,
        outbound_generation: Option<u64>,
        incoming_candidate: Option<IncomingCandidateLease>,
        mut dial_landing: Option<InFlightDial>,
        iteration_scope: &CancellationToken,
        peer_scope: &CancellationToken,
        directory: &DirectoryHandle,
    ) -> Result<()> {
        let session_generation = match outbound_generation {
            Some(generation) => generation,
            None => directory.outbound_generation(peer).await,
        };

        // The lookup is the frontend's answer, so it must not hold a drain: an
        // iteration that ends while it is pending closes the connection.
        let contact_option = select! {
            biased;
            _ = self.runtime.stop_manager.cancelled() => None,
            _ = iteration_scope.cancelled() => None,
            _ = peer_scope.cancelled() => None,
            contact = self.callbacks.get_contact(peer.to_vec()) => contact,
        };
        if iteration_scope.is_cancelled()
            || self.runtime.stop_manager.is_cancelled()
            || peer_scope.is_cancelled()
        {
            connection.close(VarInt::from_u32(0), b"manager stopped");
            return Ok(());
        }
        let contact = contact_option.unwrap_or_else(|| {
            // there may be no contact for members of a group
            debug!(event = "group_contact_created", peer.id = %peer);
            Contact {
                id: Uuid::new_v4().to_string(),
                nickname: String::from("GroupContact"),
                peer_id: peer,
                output_volume: 0_f32,
                is_room_only: true,
            }
        });

        self.audio.set_peer_output_volume(&contact)?;

        // create the state and a clone of it for the session
        let state = Arc::new(SessionState::new(session_video(&self.callbacks, peer)));
        Span::current().record("session.id", state.id.to_string());
        let local_peer = self.runtime.peer_id().await;
        let is_room = self.rooms.contains(&peer).await;
        let keep_new_session =
            should_keep_new_session(&local_peer, &peer, connection.side().is_client());
        let admission = directory
            .admit(
                peer,
                Arc::clone(&state),
                keep_new_session,
                // A contact removed since this worker captured its scope is refused.
                [
                    iteration_scope.clone(),
                    self.runtime.stop_manager.clone(),
                    peer_scope.clone(),
                ],
            )
            .await;
        let mut retained_transport = None;
        match admission {
            // Decided in a directory turn, which the iteration's drain also takes: the
            // session either lands before the drain and is torn down with the rest, or
            // sees the cancelled iteration here and is never published.
            Admission::Stopped => {
                info!(event = "session_init_manager_stopped", peer.id = %peer);
                connection.close(VarInt::from_u32(0), b"manager stopped");
                return Ok(());
            }
            Admission::Published { predecessor: None } => drop(incoming_candidate),
            Admission::Published {
                predecessor: Some(old_state),
            } => {
                warn!(
                    event = "session_collision_kept_new",
                    peer.id = %peer,
                    peer.local = %local_peer,
                    session.id = %state.id,
                    old_session.id = %old_state.id,
                    connection.side.client = connection.side().is_client()
                );
                if is_room {
                    state.defer_room_predecessor(old_state).await;
                } else {
                    // our own dial won the glare against a live session: a pending
                    // accept prompt on the loser parks for adoption rather than
                    // being cancelled
                    if connection.side().is_client() {
                        old_state.mark_replaced_by_outbound();
                    }
                    old_state.teardown().await;
                }
                // the dial has landed and replaced its predecessor
                drop(dial_landing.take());
            }
            Admission::Deferred {
                predecessor: old_state,
                candidate,
            } => {
                drop(dial_landing.take());
                drop(incoming_candidate);
                warn!(
                    event = "session_collision_deferred_candidate",
                    peer.id = %peer,
                    peer.local = %local_peer,
                    session.id = %state.id,
                    old_session.id = %old_state.id,
                    connection.side.client = connection.side().is_client()
                );

                let is_client = connection.side().is_client();
                let stream_result = if is_client {
                    Span::current().record("session.role", "dialer");
                    select! {
                        _ = candidate.cancelled() => {
                            connection.close(VarInt::from_u32(0), b"session candidate canceled");
                            return Ok(());
                        }
                        _ = connection.closed() => return Ok(()),
                        result = connection.open_bi() => result,
                    }
                } else {
                    Span::current().record("session.role", "listener");
                    select! {
                        _ = candidate.cancelled() => {
                            connection.close(VarInt::from_u32(0), b"session candidate canceled");
                            return Ok(());
                        }
                        _ = connection.closed() => return Ok(()),
                        result = connection.accept_bi() => result,
                    }
                };
                let mut transport = match stream_result {
                    Ok(streams) => SessionTransport::new(streams),
                    Err(error) => {
                        error!(event = "session_candidate_stream_failure", error = ?error, peer.id = %peer);
                        return Ok(());
                    }
                };
                if is_client {
                    select! {
                        _ = candidate.cancelled() => {
                            connection.close(VarInt::from_u32(0), b"session candidate canceled");
                            return Ok(());
                        }
                        _ = connection.closed() => return Ok(()),
                        result = write_message(&mut transport.send, &ProtocolMessage::KeepAlive) => {
                            if let Err(error) = result {
                                warn!(event = "session_candidate_bootstrap_write_failure", error = ?error, peer.id = %peer);
                                return Ok(());
                            }
                        }
                    }
                }

                loop {
                    let slot_before_read = self.call_slot.snapshot()?;
                    select! {
                        _ = candidate.cancelled() => {
                            connection.close(VarInt::from_u32(0), b"session candidate canceled");
                            return Ok(());
                        }
                        _ = connection.closed() => return Ok(()),
                        _ = old_state.finished() => break,
                        result = read_message(&mut transport.recv) => {
                            let message = match result {
                                Ok(message) => message,
                                Err(error) => {
                                    warn!(event = "session_candidate_stream_read_failure", error = ?error, peer.id = %peer);
                                    return Ok(());
                                }
                            };
                            // With an offer buffered, keep reading: the caller's withdrawal
                            // of that offer may already be queued behind it, and then the
                            // offer must not prompt once this candidate takes over.
                            if let Some(ProtocolMessage::Hello { offer_id: buffered, .. }) =
                                transport.buffered_message.front()
                            {
                                let buffered = *buffered;
                                match message {
                                    ProtocolMessage::KeepAlive => continue,
                                    ProtocolMessage::Withdraw { offer_id } => {
                                        directory.withdraw_incoming(peer, offer_id);
                                        if offer_id == buffered {
                                            transport.buffered_message.clear();
                                            transport.buffered_offer_deadline = None;
                                            info!(
                                                event = "session_candidate_offer_withdrawn",
                                                peer.id = %peer,
                                                session.id = %state.id,
                                                offer.id = offer_id
                                            );
                                        }
                                        continue;
                                    }
                                    message => {
                                        transport.buffered_message.push_back(message);
                                        break;
                                    }
                                }
                            }
                            let can_reply_busy = if matches!(
                                &message,
                                ProtocolMessage::Hello {
                                    ringtone,
                                    audio_header,
                                    room_hash: None,
                                    offer_id,
                                } if audio_header.is_valid()
                                    && ringtone_is_within_limit(ringtone)
                                    // An offer the user accepted continues its call here.
                                    && !self
                                        .call_slot
                                        .can_carry_acceptance(peer, *offer_id, state.id)?
                            ) {
                                let slot_after_read = self.call_slot.snapshot()?;
                                let predecessor_current =
                                    directory.is_current(peer, old_state.id).await;
                                !candidate.is_cancelled()
                                    && !old_state.is_finished()
                                    && predecessor_current
                                    && slot_before_read == slot_after_read
                                    && slot_after_read.state == CallSlotState::ActiveDirect
                                    && slot_after_read.direct_peer == Some(peer)
                            } else {
                                false
                            };

                            match &message {
                                ProtocolMessage::KeepAlive => {
                                    info!(event = "session_candidate_keepalive_received", peer.id = %peer);
                                    continue;
                                }
                                ProtocolMessage::Busy { .. } => continue,
                                ProtocolMessage::Hello { offer_id, .. } if can_reply_busy => {
                                    let busy = ProtocolMessage::Busy { offer_id: *offer_id };
                                    if let Err(error) = write_message(&mut transport.send, &busy).await {
                                        warn!(event = "session_candidate_busy_write_failure", error = ?error, peer.id = %peer);
                                        return Ok(());
                                    }
                                }
                                _ => {
                                    // An offer's deadline runs from its first receipt, so
                                    // the time it waits here counts against it.
                                    let is_offer = if let ProtocolMessage::Hello { offer_id, .. } = &message {
                                        let offer = directory.incoming_offers().receive(peer, *offer_id);
                                        transport.buffered_offer_deadline = Some((*offer_id, offer.deadline));
                                        true
                                    } else {
                                        false
                                    };
                                    transport.buffered_message.push_back(message);
                                    info!(
                                        event = "session_candidate_message_buffered",
                                        peer.id = %peer,
                                        session.id = %state.id,
                                        old_session.id = %old_state.id
                                    );
                                    if !is_offer {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }

                select! {
                    _ = candidate.cancelled() => {
                        connection.close(VarInt::from_u32(0), b"session candidate canceled");
                        return Ok(());
                    }
                    _ = connection.closed() => return Ok(()),
                    _ = old_state.finished() => {}
                }

                if !directory
                    .promote(peer, Arc::clone(&state), old_state.id, candidate.id())
                    .await
                {
                    connection.close(VarInt::from_u32(0), b"session predecessor replaced");
                    return Ok(());
                }
                retained_transport = Some(transport);
                info!(
                    event = "session_collision_candidate_promoted",
                    peer.id = %peer,
                    session.id = %state.id,
                    old_session.id = %old_state.id
                );
            }
            Admission::KeptExisting {
                predecessor: old_state,
            } => {
                drop(dial_landing.take());
                drop(incoming_candidate);
                warn!(
                    event = "session_collision_kept_existing",
                    peer.id = %peer,
                    peer.local = %local_peer,
                    session.id = %state.id,
                    old_session.id = %old_state.id,
                    connection.side.client = connection.side().is_client()
                );
                state.teardown().await;
                connection.close(VarInt::from_u32(0), &[]);
                return Ok(());
            }
        }
        drop(dial_landing);

        self.rooms.request_reconcile();

        // connection monitor sends SessionStatus::Connected to the frontend
        let state_clone = state.clone();
        let events = self.events.clone();
        let connection_clone = connection.clone();
        spawn_task(async move {
            state_clone
                .connection_monitor(connection_clone, events, peer)
                .await;
        });

        let _ = self
            .session_outer(
                peer,
                &connection,
                &state,
                &contact,
                retained_transport,
                directory,
            )
            .await;
        state.mark_finished();

        let restored_room_predecessor =
            if let Some(predecessor) = state.take_deferred_room_predecessor().await {
                if directory
                    .restore_room_predecessor(peer, state.id, Arc::clone(&predecessor))
                    .await
                {
                    true
                } else {
                    predecessor.teardown().await;
                    false
                }
            } else {
                false
            };
        if restored_room_predecessor {
            connection.close(VarInt::from_u32(0), b"replacement aborted");
        }

        // A session that is no longer the current entry for `peer` (collision-loser
        // cleanup, a reset drain, or contact removal) does not own the connection,
        // the call slot, the output volume or the Inactive status; its replacement
        // or the drain does. Otherwise the directory closes the connection, releases
        // pending ownership and removes the entry in one turn, after any deferred
        // candidate behind this session has resolved.
        let mut awaited = None;
        let (still_current, pending_call_ended) = loop {
            match directory.retire(peer, state.id, awaited).await? {
                Retirement::WaitForCandidate(resolution) => {
                    if awaited.is_none() {
                        info!(
                            event = "session_candidate_resolution_wait",
                            peer.id = %peer,
                            session.id = %state.id
                        );
                    }
                    resolution.completed().await;
                    awaited = Some(resolution.id());
                }
                Retirement::Done {
                    still_current,
                    pending_call_ended,
                } => break (still_current, pending_call_ended),
            }
        };
        if still_current {
            // this session still owned the connection
            connection.close(VarInt::from_u32(0), &[]);
        } else {
            debug!(
                event = "session_cleanup_skipped_replaced",
                peer.id = %peer,
                session.id = %state.id
            );
        }

        if pending_call_ended {
            warn!(event = "session_error_while_call_pending_candidate_aborted");
            let message = CallEndMessage::from_text(peer_goodbye_reason_message(
                &contact.nickname,
                GoodbyeReason::SessionStopped,
            ));
            self.events
                .call_state(CallState::CallEnded(message.into_string(), true));
        }

        // avoid sending session statuses for dummy contacts
        if still_current && !contact.is_room_only {
            self.emit_inactive(directory, peer, session_generation)
                .await;
        }
        if still_current {
            self.rooms.request_reconcile();
        }

        info!(event = "session_cleaned_up", session.id = %state.id);
        Ok(())
    }

    /// Emits `Inactive` for a retired session unless a newer attempt or
    /// session for the peer exists.
    async fn emit_inactive(
        &self,
        directory: &DirectoryHandle,
        peer: PublicKey,
        session_generation: u64,
    ) {
        match directory.inactive_status(peer, session_generation).await {
            StatusDecision::Emit => self.events.session_status(SessionStatus::Inactive, peer),
            StatusDecision::Stale => debug!(
                event = "session_inactive_stale_outbound_attempt",
                peer.id = %peer,
                session_generation
            ),
            StatusDecision::SuppressedActiveSession => debug!(
                event = "session_inactive_suppressed_active_session",
                peer.id = %peer,
                session_generation
            ),
        }
    }
}

pub(super) struct SessionTransport {
    pub(super) send: FramedWrite<SendStream, LengthDelimitedCodec>,
    pub(super) recv: FramedRead<RecvStream, LengthDelimitedCodec>,
    /// Messages read before promotion: at most an offer and the message after it.
    pub(super) buffered_message: VecDeque<ProtocolMessage>,
    /// The deadline the buffered offer got when it arrived. The wait for
    /// promotion can outlast the offer registry's memory of it, and the offer
    /// must not get a fresh deadline then.
    pub(super) buffered_offer_deadline: Option<(u64, Instant)>,
}

impl SessionTransport {
    pub(super) fn new((send, recv): (SendStream, RecvStream)) -> Self {
        Self {
            send: LengthDelimitedCodec::builder()
                .max_frame_length(SESSION_MAX_FRAME_LENGTH)
                .length_field_type::<u64>()
                .new_write(send),
            recv: LengthDelimitedCodec::builder()
                .max_frame_length(SESSION_MAX_FRAME_LENGTH)
                .length_field_type::<u64>()
                .new_read(recv),
            buffered_message: VecDeque::new(),
            buffered_offer_deadline: None,
        }
    }
}
