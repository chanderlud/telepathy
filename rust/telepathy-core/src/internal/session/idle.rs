//! The idle session loop. Between calls a session reads the control stream,
//! sends keepalives and dispatches peer offers, local starts and room
//! reconciliation into negotiation.

use super::bootstrap::SessionTransport;
use super::negotiation::{
    IncomingCallArgs, OutgoingCallArgs, PENDING_OUTGOING_REPLACEMENT_GRACE, VoidOffers,
};
use crate::internal::call::slot::CallSlotState;
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::directory::{DirectoryHandle, Rearm, SessionErrorEnd};
use crate::internal::error::{CallEndMessage, Error, peer_goodbye_reason_message};
use crate::internal::messages::{GoodbyeReason, ProtocolMessage, RejectReason};
use crate::internal::session::Sessions;
use crate::internal::session::{ControlWriter, SessionState, StartPermitUse, read_message};
use crate::internal::{
    HELLO_TIMEOUT, KEEP_ALIVE, MAX_RINGTONE_LENGTH, OFFER_ANSWER_MARGIN, Result,
};
use crate::types::{CallState, Contact};
use iroh::PublicKey;
use iroh::endpoint::{Connection, RecvStream};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, Interval, interval, sleep};
use tokio_util::codec::{FramedRead, LengthDelimitedCodec};
use tracing::{Span, debug, error, field, info, instrument, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::{Interval, interval, sleep};

/// How long the peer may take to open the control stream. A real one opens it as soon as
/// it connects, and a call waits no longer than for an answer.
const STREAM_OPEN_TIMEOUT: Duration = HELLO_TIMEOUT.saturating_add(OFFER_ANSWER_MARGIN);

impl<C, H> Sessions<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Runs session_inner as many times as needed, performs cleanup if needed
    #[instrument(
        name = "session.run",
        skip_all,
        fields(
            peer.id = %peer,
            session.id = %state.id,
            peer.nickname = %contact.nickname,
            session.role = field::Empty
        )
    )]
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn session_outer(
        &self,
        peer: PublicKey,
        connection: &Connection,
        state: &Arc<SessionState>,
        contact: &Contact,
        retained_transport: Option<SessionTransport>,
        directory: &DirectoryHandle,
    ) -> Result<()> {
        let uses_retained_transport = retained_transport.is_some();
        let transport = match retained_transport {
            Some(transport) => transport,
            None => {
                let opened = async {
                    if connection.side().is_client() {
                        Span::current().record("session.role", "dialer");
                        connection.open_bi().await
                    } else {
                        Span::current().record("session.role", "listener");
                        connection.accept_bi().await
                    }
                };
                // A peer that connects and never opens the stream must not hold the
                // session's teardown or a call. A call the user has not ended ends with
                // this session.
                let stream_result = select! {
                    biased;
                    _ = state.stop_session.cancelled() => return Ok(()),
                    error = self.end_unplaced_calls(peer) => return Err(error),
                    result = opened => result,
                    _ = sleep(STREAM_OPEN_TIMEOUT) => {
                        warn!(event = "session_stream_never_opened", peer.id = %peer);
                        return Ok(());
                    }
                };

                match stream_result {
                    Ok(streams) => SessionTransport::new(connection, streams),
                    Err(error) => {
                        error!(event = "session_stream_failure", error = ?error, peer.id = %peer);
                        return Ok(());
                    }
                }
            }
        };

        // controls keep alive messages
        let mut keep_alive = interval(KEEP_ALIVE);
        if uses_retained_transport {
            keep_alive.reset();
        }
        let SessionTransport {
            mut send,
            mut recv,
            buffered_message,
            buffered_offer_deadline,
        } = transport;

        // The user hung up on an offer to this peer while a collision was replacing the
        // session that carried it, so the hang-up may never have reached the peer, whose
        // prompt is then parked waiting for a re-drive. Withdraw the offer first thing.
        for offer_id in directory.withdrawn().take(peer) {
            info!(event = "withdrawn_offer_sent", peer.id = %peer, session.id = %state.id, offer.id = offer_id);
            if let Err(error) = send.enqueue(&ProtocolMessage::Withdraw { offer_id }) {
                warn!(event = "withdrawn_offer_send_failed", ?error, peer.id = %peer);
            }
        }

        // the dialer for room sessions always starts a call
        if connection.side().is_client()
            && let Some(room) = self.rooms.active_for(&peer).await
        {
            state.notify_room_reconcile(room.generation);
        } else {
            // Re-arm a pending outgoing call intent that may have been notified to a stale
            // session for this peer. Without this, a session-collision replacement loses the
            // user's start_call intent
            if directory.rearm_pending_outgoing(peer, state.id).await? != Rearm::NotPending {
                info!(
                    event = "session_rearmed_pending_outgoing",
                    peer.id = %peer,
                    session.id = %state.id
                );
            }
        }

        let mut io = SessionIo {
            send: &mut send,
            recv: &mut recv,
            connection,
            state,
            keep_alive: &mut keep_alive,
            buffered_message,
            buffered_offer_deadline,
            void_offers: VoidOffers::default(),
            directory,
        };

        loop {
            let result = self.session_inner(contact, &mut io).await;

            match (result, contact.is_room_only) {
                (Ok(step), room_only) if !step.keeps_session(room_only) => {
                    if step == SessionStep::LegFinished {
                        info!(event = "session_room_only_completed", peer.id = %contact.peer_id);
                    }
                    break;
                }
                (Ok(SessionStep::LegFinished), _) => {
                    debug!(event = "session_continuing_after_call");
                }
                (Ok(_), _) => {}
                (Err(error), room_only) => {
                    let peer = contact.peer_id;
                    let call_slot = &self.call_slot;
                    let in_room = self.rooms.contains(&peer).await;
                    // A critical transport error with a pending outgoing call is usually a
                    // dial glare: the peer's collision winner tore down this session's
                    // connection, and the replacement session is already on its way. Give it
                    // a brief window to arrive — the still-current check below then skips
                    // terminalization and the replacement re-drives the call — instead of
                    // ending the call just before the replacement installs. When a deferred
                    // candidate is already parked on this session, the existing candidate
                    // resolution owns preservation, and the wait returns at once.
                    let pending_call = call_slot.snapshot().ok().filter(|call| {
                        call.state == CallSlotState::PendingOutgoing
                            && call.direct_peer == Some(peer)
                    });
                    if error.is_session_critical()
                        && let Some(pending_call) = pending_call
                    {
                        self.wait_for_pending_outgoing_replacement(
                            directory,
                            peer,
                            state.id,
                            pending_call,
                            Instant::now() + PENDING_OUTGOING_REPLACEMENT_GRACE,
                            false,
                        )
                        .await;
                    }
                    // The directory reads the slot owner and the current session in one
                    // turn; a split read could observe a newer call's slot between the two
                    // checks and release it.
                    let call_ended = match directory
                        .end_call_on_session_error(
                            peer,
                            state.id,
                            error.is_session_critical(),
                            room_only || in_room,
                        )
                        .await?
                    {
                        Some(SessionErrorEnd::Active) => Some((
                            CallEndMessage::from_error(&error),
                            false,
                            "session_error_while_call_active",
                        )),
                        Some(SessionErrorEnd::PendingOutgoing) => Some((
                            CallEndMessage::from_text(peer_goodbye_reason_message(
                                &self.current_contact(contact).nickname,
                                GoodbyeReason::SessionStopped,
                            )),
                            true,
                            "session_error_while_call_pending",
                        )),
                        None => None,
                    };
                    if let Some((message, remote, event)) = call_ended {
                        warn!(event, ?error);
                        self.events
                            .call_state(CallState::CallEnded(message.into_string(), remote));
                    }

                    if room_only || error.is_session_critical() {
                        // session cannot recover from these errors
                        error!(event = "session_error_critical", ?error);
                        break;
                    } else if state.unexpected_messages.may_log() {
                        // A message that cannot be read is the only such error a peer
                        // can repeat.
                        warn!(event = "session_error_recoverable", ?error);
                    }
                }
            }
        }
        // A candidate waiting for this session can take over now. It must not wait for
        // this session's peer to receive the last messages.
        state.mark_finished();
        send.finish().await;
        Ok(())
    }

    /// Ends each outgoing call to `peer` that the user hangs up on while this session has
    /// no control stream to place it on. Returns only when the call slot fails.
    async fn end_unplaced_calls(&self, peer: PublicKey) -> Error {
        loop {
            let call = self.call_slot.hang_up_requested(peer).await;
            let ended = if call.state == CallSlotState::PendingOutgoing {
                self.call_slot.release_if_match(call).map(|_| ())
            } else {
                // The call runs on a session that this one replaced, which ends it.
                self.call_slot.wait_for_change(call).await
            };
            if let Err(error) = ended {
                return error;
            }
        }
    }

    /// One step of the idle loop: waits for the next event on the session and handles it.
    #[instrument(
        name = "session.iter",
        skip_all,
        fields(peer.id = %contact.peer_id, room.hash = field::Empty, room.generation = field::Empty)
    )]
    async fn session_inner(
        &self,
        contact: &Contact,
        io: &mut SessionIo<'_>,
    ) -> Result<SessionStep> {
        info!(event = "session_waiting_for_event");

        select! {
            _ = io.state.stop_session.cancelled() => {
                info!(event = "session_stopped");
                Ok(SessionStep::Stop)
            },
            // A session that exists only for a room member has nothing left to wait for
            // once no room admits the member. Its keepalives would otherwise hold it.
            _ = self.rooms.no_longer_admits(&contact.peer_id), if contact.is_room_only => {
                info!(event = "session_room_only_room_ended");
                Ok(SessionStep::Stop)
            },
            result = read_session_message(&mut io.buffered_message, io.recv) => {
                info!(event = "session_message_received", ?result);
                let mut other_ringtone = None;
                let remote_audio_header;
                let peer_room_hash;
                let offer_id;
                let offer_deadline;
                let message = result?;
                io.state.observe_peer_message(&message);
                let peer = contact.peer_id;

                match message {
                    ProtocolMessage::Hello { ringtone, audio_header, room_hash, offer_id: offered } => {
                        let reject = ProtocolMessage::Reject {
                            offer_id: offered,
                            reason: RejectReason::Declined,
                        };
                        if !audio_header.is_valid() {
                            warn!(event = "invalid_audio_header_rejected");
                            io.send.enqueue(&reject)?;
                            return Ok(SessionStep::Stop);
                        }
                        if !ringtone_is_within_limit(&ringtone) {
                            warn!(
                                event = "oversized_ringtone_rejected",
                                size = ringtone.as_ref().map_or(0, Vec::len),
                                limit = MAX_RINGTONE_LENGTH
                            );
                            io.send.enqueue(&reject)?;
                            return Ok(SessionStep::Stop);
                        }

                        // One deadline per offer, from its first receipt on any session
                        // of this peer: a re-drive, a prompt transfer or a Hello that
                        // waited on a deferred candidate keeps it.
                        let offer = io.directory.incoming_offers().receive(peer, offered);
                        // An offer a deferred candidate buffered keeps the deadline it got
                        // on arrival, even if the registry forgot it during the wait.
                        let offer_deadline_on_arrival = io
                            .buffered_offer_deadline
                            .take_if(|(buffered, _)| *buffered == offered)
                            .map_or(offer.deadline, |(_, deadline)| deadline.min(offer.deadline));
                        if offer.is_withdrawn() {
                            info!(event = "incoming_offer_withdrawn_discarded", peer.id = %peer, offer.id = offered);
                            return Ok(SessionStep::Continue);
                        }
                        if Instant::now() >= offer_deadline_on_arrival
                            && !self
                                .call_slot
                                .can_carry_acceptance(peer, offered, io.state.id)?
                        {
                            info!(event = "incoming_offer_expired_discarded", peer.id = %peer, offer.id = offered);
                            _ = io.send.enqueue(&ProtocolMessage::Reject {
                                offer_id: offered,
                                reason: RejectReason::Unanswered,
                            });
                            return Ok(SessionStep::Continue);
                        }

                        remote_audio_header = audio_header;
                        peer_room_hash = room_hash;
                        offer_id = offered;
                        offer_deadline = offer_deadline_on_arrival;
                        if self.audio.play_custom_ringtones.load(Relaxed) {
                            other_ringtone = ringtone;
                        }
                    },
                    ProtocolMessage::KeepAlive => return Ok(SessionStep::Continue),
                    ProtocolMessage::Withdraw { offer_id } => {
                        self.peer_withdrew_offer(io.directory, peer, offer_id);
                        return Ok(SessionStep::Continue);
                    }
                    // The peer accepted an offer no call can start on, and now runs a
                    // call this side is not in.
                    ProtocolMessage::HelloAck { offer_id, .. } if io.void_offers.take(offer_id) => {
                        info!(event = "void_offer_acceptance_ended", peer.id = %peer, offer.id = offer_id);
                        io.send.enqueue(&ProtocolMessage::goodbye())?;
                        // The peer may hang up on that call at the same moment.
                        io.state.expect_crossing_goodbye();
                        return Ok(SessionStep::Continue);
                    }
                    // An answer the peer sent after this side's negotiation for that
                    // offer had already ended.
                    message @ (ProtocolMessage::HelloAck { .. }
                    | ProtocolMessage::Reject { .. }
                    | ProtocolMessage::Busy { .. }) => {
                        info!(event = "stale_offer_answer_ignored", peer.id = %peer, offer.id = message.answered_offer());
                        return Ok(SessionStep::Continue);
                    }
                    message => {
                        if io.state.unexpected_messages.may_log() {
                            warn!(event = "session_message_unexpected", ?message);
                        }
                        return Ok(SessionStep::Continue);
                    }
                }

                let room = if peer_room_hash.is_some() {
                    self.rooms.incoming_for(&contact.peer_id).await?
                } else {
                    None
                };
                if let Some(room) = room {
                    Span::current().record("room.hash", room.hash);
                    Span::current().record("room.generation", room.generation);
                }
                let outcome = self
                    .negotiate_incoming_call(
                        io,
                        IncomingCallArgs {
                            contact,
                            remote_audio_header,
                            peer_room_hash,
                            other_ringtone,
                            room,
                            offer_id,
                            offer_deadline,
                        },
                    )
                    .await?;
                Ok(outcome.to_step())
            }
            _ = io.state.start_call_requested(&self.call_slot, StartPermitUse::Dial) => {
                let room = self.rooms.active_for(&contact.peer_id).await;
                if let Some(room) = room {
                    Span::current().record("room.hash", room.hash);
                    Span::current().record("room.generation", room.generation);
                }
                let outcome = self
                    .negotiate_outgoing_call(
                        io,
                        OutgoingCallArgs {
                            contact: &self.current_contact(contact),
                            room,
                        },
                    )
                    .await?;
                Ok(outcome.to_step())
            }
            _ = io.state.reconcile_room_call.notified() => {
                let Some(expected_generation) = io.state.take_room_reconcile_generation() else {
                    debug!(event = "room_reconcile_call_discarded_missing_generation");
                    return Ok(SessionStep::Continue);
                };
                let Some(room) = self.rooms.active_for(&contact.peer_id).await
                    .filter(|room| room.generation == expected_generation)
                else {
                    debug!(event = "room_reconcile_call_discarded_stale_generation",
                        expected_room_generation = expected_generation);
                    return Ok(SessionStep::Continue);
                };
                Span::current().record("room.hash", room.hash);
                Span::current().record("room.generation", room.generation);
                let outcome = self
                    .negotiate_outgoing_call(
                        io,
                        OutgoingCallArgs {
                            contact,
                            room: Some(room),
                        },
                    )
                    .await?;
                Ok(outcome.to_step())
            }
            _ = io.keep_alive.tick() => {
                debug!(event = "session_keep_alive_sent");
                io.send.enqueue(&ProtocolMessage::KeepAlive)?;
                Ok(SessionStep::Continue)
            },
        }
    }
}

/// What one step of the idle loop did, which decides whether the session waits for
/// another event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SessionStep {
    /// Routine traffic that neither started nor ended a call: a keepalive either way, a
    /// withdrawal, an answer or a notification for something already over, or an offer
    /// discarded before any negotiation.
    Continue,
    /// A negotiation ran to its end, with or without a call or a room leg.
    LegFinished,
    /// The session was stopped, its peer sent an offer no app sends, or the room it
    /// existed for is over.
    Stop,
}

impl SessionStep {
    /// Whether the session waits for another event. A contact's session outlives its
    /// calls. A session that exists only for a room member carries one leg and ends with
    /// it, and routine traffic before that leg leaves it waiting.
    fn keeps_session(self, room_only: bool) -> bool {
        match self {
            Self::Continue => true,
            Self::LegFinished => !room_only,
            Self::Stop => false,
        }
    }
}

/// Shared session transport and control handles passed through negotiation and handshake.
pub(crate) struct SessionIo<'a> {
    pub(crate) send: &'a mut ControlWriter,
    pub(crate) recv: &'a mut FramedRead<RecvStream, LengthDelimitedCodec>,
    pub(crate) connection: &'a Connection,
    pub(crate) state: &'a Arc<SessionState>,
    pub(crate) keep_alive: &'a mut Interval,
    /// Messages a deferred candidate read before promotion, oldest first.
    pub(super) buffered_message: VecDeque<ProtocolMessage>,
    /// The arrival deadline of the offer in `buffered_message`, if any.
    pub(super) buffered_offer_deadline: Option<(u64, Instant)>,
    /// Offers of this side whose acceptance is answered with a goodbye.
    pub(super) void_offers: VoidOffers,
    /// The directory of the iteration this session belongs to.
    pub(crate) directory: &'a DirectoryHandle,
}

pub(super) async fn read_session_message(
    buffered_message: &mut VecDeque<ProtocolMessage>,
    recv: &mut FramedRead<RecvStream, LengthDelimitedCodec>,
) -> Result<ProtocolMessage> {
    if let Some(message) = buffered_message.pop_front() {
        Ok(message)
    } else {
        read_message(recv).await
    }
}

pub(super) fn ringtone_is_within_limit(ringtone: &Option<Vec<u8>>) -> bool {
    ringtone
        .as_ref()
        .is_none_or(|ringtone| ringtone.len() <= MAX_RINGTONE_LENGTH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::messages::AudioHeader;
    use speedy::{Readable, Writable};

    #[test]
    fn oversized_hello_ringtone_is_rejected_before_prompting() {
        let message = ProtocolMessage::Hello {
            ringtone: Some(vec![0; MAX_RINGTONE_LENGTH + 1]),
            audio_header: AudioHeader {
                sample_rate: 48_000,
                codec_enabled: true,
                vbr: false,
                residual_bits: 4.0,
            },
            room_hash: None,
            offer_id: 0x5f3a_9c1e_d2b4_8e07,
        };
        let encoded = message.write_to_vec().unwrap();
        let ProtocolMessage::Hello { ringtone, .. } =
            ProtocolMessage::read_from_buffer(&encoded).unwrap()
        else {
            panic!("expected Hello message");
        };

        assert!(!ringtone_is_within_limit(&ringtone));
    }

    /// Only a stop ends a contact's session. A session that exists for a room member
    /// also ends with its one leg, and never on routine traffic.
    #[test]
    fn routine_traffic_never_ends_a_session() {
        let cases = [
            // (step, a contact's session waits on, a room member's session waits on)
            (SessionStep::Continue, true, true),
            (SessionStep::LegFinished, true, false),
            (SessionStep::Stop, false, false),
        ];
        for (step, contact, room_member) in cases {
            assert_eq!(step.keeps_session(false), contact, "{step:?} for a contact");
            assert_eq!(
                step.keeps_session(true),
                room_member,
                "{step:?} for a room member"
            );
        }
    }
}
