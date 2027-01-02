//! Session bootstrap: admission into the iteration's directory, deferred
//! collision candidates, the control stream and retirement.

use super::idle::ringtone_is_within_limit;
use crate::engine::Result;
use crate::engine::call::slot::CallSlotState;
use crate::engine::directory::collision::should_keep_new_session;
use crate::engine::directory::{
    Admission, DirectoryHandle, InFlightDial, IncomingCandidateLease, Retirement, StatusDecision,
};
use crate::engine::error::peer_goodbye_reason_message;
use crate::engine::session::Sessions;
use crate::engine::session::messages::{GoodbyeReason, ProtocolMessage};
use crate::engine::session::{ControlReader, ControlWriter, SessionState};
use crate::engine::video::call::session_video;
use crate::types::Contact;
use iroh::PublicKey;
use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt};
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tracing::{Span, debug, error, field, info, instrument, warn};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

impl<H> Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    #[instrument(name = "session.init", skip_all, fields(peer.id = %peer, session.id = field::Empty))]
    #[allow(clippy::too_many_arguments)]
    pub(in crate::engine) async fn initialize_session(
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

        let contact = match self.runtime.contact(peer) {
            Some(contact) => contact,
            // there may be no contact for members of a group
            None => {
                debug!(event = "group_contact_created", peer.id = %peer);
                Contact {
                    id: Uuid::new_v4().to_string(),
                    nickname: String::from("GroupContact"),
                    peer_id: peer,
                    output_volume: self.audio.member_volume(&peer)?,
                    is_room_only: true,
                }
            }
        };

        self.audio.set_peer_output_volume(&contact)?;

        let state = Arc::new(SessionState::new(session_video(&self.events, peer)));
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
            // The drain takes a directory turn too, so the session either lands before it
            // and is torn down with the rest, or sees the cancelled iteration here.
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
                    // Our own dial won against a live session. A pending accept prompt on
                    // the loser waits for the replacement instead of being cancelled.
                    if connection.side().is_client() {
                        old_state.mark_replaced_by_outbound();
                    }
                    old_state.teardown().await;
                }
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
                old_state.challenge_for_newer_connection(&connection);

                let is_client = connection.side().is_client();
                let opened = async {
                    if is_client {
                        Span::current().record("session.role", "dialer");
                        connection.open_bi().await
                    } else {
                        Span::current().record("session.role", "listener");
                        connection.accept_bi().await
                    }
                };
                // Once the predecessor is gone this session takes over even without a
                // stream. It then waits for one like any other session, which bounds the
                // wait.
                let stream_result = select! {
                    _ = candidate.cancelled() => {
                        connection.close(VarInt::from_u32(0), b"session candidate canceled");
                        return Ok(());
                    }
                    _ = connection.closed() => return Ok(()),
                    _ = old_state.finished() => None,
                    result = opened => Some(result),
                };
                let mut transport = match stream_result {
                    Some(Ok(streams)) => Some(SessionTransport::new(&connection, streams)),
                    Some(Err(error)) => {
                        error!(event = "session_candidate_stream_failure", error = ?error, peer.id = %peer);
                        return Ok(());
                    }
                    None => None,
                };
                if is_client
                    && let Some(transport) = &mut transport
                    && let Err(error) = transport.send.enqueue(&ProtocolMessage::KeepAlive)
                {
                    warn!(event = "session_candidate_bootstrap_write_failure", error = ?error, peer.id = %peer);
                    return Ok(());
                }

                while let Some(transport) = &mut transport {
                    let slot_before_read = self.call_slot.snapshot();
                    select! {
                        _ = candidate.cancelled() => {
                            connection.close(VarInt::from_u32(0), b"session candidate canceled");
                            return Ok(());
                        }
                        _ = connection.closed() => return Ok(()),
                        _ = old_state.finished() => break,
                        result = transport.recv.read_ahead() => {
                            let message = match result {
                                Ok(message) => message,
                                Err(error) => {
                                    warn!(event = "session_candidate_stream_read_failure", error = ?error, peer.id = %peer);
                                    return Ok(());
                                }
                            };
                            // The offer can be on the session this one waits for, which would
                            // answer it, or buffered here, where it must not prompt later.
                            if let ProtocolMessage::Withdraw { offer_id } = message {
                                directory.withdraw_incoming(peer, offer_id);
                                if transport.recv.held_offer() == Some(offer_id) {
                                    transport.recv.forget_held();
                                    transport.buffered_offer_deadline = None;
                                }
                                info!(
                                    event = "session_candidate_offer_withdrawn",
                                    peer.id = %peer,
                                    session.id = %state.id,
                                    offer.id = offer_id
                                );
                                continue;
                            }
                            // With an offer buffered, keep reading: its withdrawal may already
                            // be queued behind it.
                            if transport.recv.held_offer().is_some() {
                                match message {
                                    ProtocolMessage::KeepAlive => continue,
                                    message => {
                                        transport.recv.hold(message);
                                        info!(
                                            event = "session_candidate_followup_buffered",
                                            peer.id = %peer,
                                            session.id = %state.id
                                        );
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
                                        .can_carry_acceptance(peer, *offer_id, state.id)
                            ) {
                                let slot_after_read = self.call_slot.snapshot();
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
                                    if let Err(error) = transport.send.enqueue(&busy) {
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
                                    transport.recv.hold(message);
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
                retained_transport = transport;
                info!(
                    event = "session_collision_candidate_promoted",
                    peer.id = %peer,
                    session.id = %state.id,
                    old_session.id = %old_state.id
                );
            }
        }
        drop(dial_landing);

        self.rooms.request_reconcile();

        // The monitor is polled only as part of the session, so it cannot outlive it.
        // When it ends first, on a closed connection, the session still ends by itself.
        {
            let session = self.session_outer(
                peer,
                &connection,
                &state,
                &contact,
                retained_transport,
                directory,
            );
            let monitor = state.connection_monitor(&connection, directory, &self.events, peer);
            tokio::pin!(session, monitor);
            let mut monitoring = true;
            loop {
                select! {
                    _ = &mut session => break,
                    _ = &mut monitor, if monitoring => monitoring = false,
                }
            }
        }
        state.mark_finished();
        state.unexpected_messages.log_total();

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

        // A session that is no longer the current entry for `peer` does not own the
        // connection, the call slot, the output volume or the Inactive status. Its
        // replacement or the drain does.
        let mut awaited = None;
        let still_current = loop {
            let message = peer_goodbye_reason_message(
                &self.current_contact(&contact).nickname,
                GoodbyeReason::SessionStopped,
            );
            match directory
                .retire(peer, state.id, awaited, (message, true))
                .await?
            {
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
                Retirement::Done { still_current } => break still_current,
            }
        };
        if still_current {
            connection.close(VarInt::from_u32(0), &[]);
        } else {
            debug!(
                event = "session_cleanup_skipped_replaced",
                peer.id = %peer,
                session.id = %state.id
            );
        }

        // avoid sending session statuses for dummy contacts
        if still_current && !self.current_contact(&contact).is_room_only {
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
        match directory
            .emit_inactive(peer, session_generation, self.events.clone())
            .await
        {
            StatusDecision::Emit => {}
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
    pub(super) send: ControlWriter,
    pub(super) recv: ControlReader,
    /// The deadline the buffered offer got when it arrived. The offer registry can forget
    /// it before promotion, and the offer must not get a fresh one then.
    pub(super) buffered_offer_deadline: Option<(u64, Instant)>,
}

impl SessionTransport {
    pub(super) fn new(connection: &Connection, (send, recv): (SendStream, RecvStream)) -> Self {
        Self {
            send: ControlWriter::new(connection.clone(), send),
            recv: ControlReader::new(recv),
            buffered_offer_deadline: None,
        }
    }
}
