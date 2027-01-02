//! One room member's leg on its session: joins the room controller, relays
//! terminal controls and leaves without stranding latched notifications.

use crate::engine::Result;
use crate::engine::media::EarlyCallState;
use crate::engine::room::RoomIdentity;
use crate::engine::session::Sessions;
use crate::engine::session::messages::{
    ProtocolMessage, RoomControl, RoomJoinAdmission, RoomMessage,
};
use crate::engine::session::{ControlReader, ControlWriter, SessionState};
use iroh::PublicKey;
use iroh::endpoint::Connection;
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::mpsc::unbounded_channel;
use tokio::sync::oneshot;
use tracing::{debug, info, instrument, warn};

impl<H> Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    #[instrument(
        name = "room.handshake",
        skip_all,
        fields(peer.id = %call_state.peer, call.kind = "room")
    )]
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn room_handshake(
        &self,
        send: &mut ControlWriter,
        recv: &mut ControlReader,
        connection: &Connection,
        call_state: EarlyCallState,
        session: &Arc<SessionState>,
        expected_room: RoomIdentity,
        accepted_offer: Option<u64>,
    ) -> Result<()> {
        let peer_id = call_state.peer;
        let connection_id = connection.stable_id();
        let Some((sender, cancel)) = self
            .rooms
            .await_handshake(&session.stop_session, &peer_id, expected_room)
            .await?
        else {
            self.abandon_room_handshake(send);
            return Ok(());
        };
        let (terminal_sender, mut terminal_receiver) = unbounded_channel();
        let (admission_sender, mut admission_receiver) = oneshot::channel();
        let mut terminal_controls_open = true;

        let join_sent = select! {
            biased;
            _ = session.stop_session.cancelled() => false,
            _ = cancel.cancelled() => false,
            result = sender.send(RoomMessage::Join {
                connection: connection.clone(),
                state: call_state,
                session_id: session.id,
                statistics: session.statistics.clone(),
                terminal_sender,
                admission_sender,
            }) => result.is_ok(),
        };
        if !join_sent {
            self.abandon_room_handshake(send);
            return Ok(());
        }

        let leave = || RoomMessage::Leave {
            peer: peer_id,
            connection_id,
        };
        let mut member_left = false;
        let admitted = loop {
            select! {
                biased;
                _ = session.stop_session.cancelled() => break false,
                _ = cancel.cancelled() => break false,
                result = &mut admission_receiver => {
                    break matches!(result, Ok(RoomJoinAdmission::Admitted));
                }
                // The room opens a speaker for the member first, which can take seconds.
                // The leave ends that, and the room answers the join at once.
                result = recv.next(), if !member_left => {
                    if ends_leg(result, session, peer_id, accepted_offer) {
                        member_left = true;
                        _ = sender.send(leave()).await;
                    }
                }
            }
        };
        // The leave above takes the leg out again if the room had admitted it. A member
        // that left gets no goodbye, as after its admission.
        if member_left {
            self.rooms.request_reconcile();
            return Ok(());
        }
        if !admitted {
            // The controller can have admitted the leg just before the session stopped.
            admission_receiver.close();
            if let Ok(RoomJoinAdmission::Admitted) = admission_receiver.try_recv() {
                _ = sender.send(leave()).await;
            }
            self.abandon_room_handshake(send);
            return Ok(());
        }
        session.complete_room_replacement().await;
        if self.rooms.active_for(&peer_id).await != Some(expected_room) {
            self.abandon_room_handshake(send);
            return Ok(());
        }
        let room_generation = expected_room.generation;
        session.admit_to_room(room_generation);

        loop {
            select! {
                biased;

                control = terminal_receiver.recv(), if terminal_controls_open => {
                    match control {
                        Some(RoomControl::Goodbye(reason)) => {
                            info!(event = "room_control_goodbye_sending", peer.id = %peer_id, ?reason);
                            _ = send.enqueue(&ProtocolMessage::Goodbye { reason });
                            break;
                        }
                        None => {
                            terminal_controls_open = false;
                        }
                    }
                }
                _ = session.stop_session.cancelled() => {
                    info!(event = "room_session_stopped_sending_goodbye", peer.id = %peer_id);
                    _ = send.enqueue(&ProtocolMessage::goodbye());
                    break
                }
                _ = cancel.cancelled() => {
                    info!(event = "room_cancelled_sending_goodbye", peer.id = %peer_id);
                    _ = send.enqueue(&ProtocolMessage::goodbye());
                    break
                }
                result = recv.next() => {
                    if ends_leg(result, session, peer_id, accepted_offer) {
                        break;
                    }
                }
            }
        }

        if session.discard_room_reconcile(room_generation) {
            debug!(
                event = "room_handshake_discarded_stale_reconcile",
                peer.id = %peer_id
            );
        }
        session.leave_room(room_generation);
        self.rooms.request_reconcile();

        // sender may already be closed at this point
        _ = sender.send(leave()).await;
        Ok(())
    }

    /// Ends a room handshake that never reached the admitted control loop. The idle
    /// session discards stale permits by their generation, so none is drained here.
    pub(super) fn abandon_room_handshake(&self, send: &mut ControlWriter) {
        _ = send.enqueue(&ProtocolMessage::goodbye());
        self.rooms.request_reconcile();
    }
}

/// Whether what the session of the member `peer_id` read ends its leg: the member's
/// goodbye, the withdrawal of its accepted offer, or a transport that failed.
fn ends_leg(
    result: Result<ProtocolMessage>,
    session: &SessionState,
    peer_id: PublicKey,
    accepted_offer: Option<u64>,
) -> bool {
    match result {
        Ok(ProtocolMessage::Goodbye { reason }) => {
            info!(event = "room_goodbye_received", peer.id = %peer_id, ?reason);
            true
        }
        // The member gave up before this side's answer reached it. It never joined, so no
        // goodbye follows, and its next offer is a new one.
        Ok(ProtocolMessage::Withdraw { offer_id }) if Some(offer_id) == accepted_offer => {
            info!(event = "room_offer_withdrawn", peer.id = %peer_id, offer.id = offer_id);
            true
        }
        Ok(ProtocolMessage::Chat { .. }) => {
            // TODO handle chat messages
            false
        }
        Err(error) => {
            warn!(event = "room_transport_error", peer.id = %peer_id, ?error);
            true
        }
        Ok(other) => {
            if session.unexpected_messages.may_log() {
                warn!(event = "room_handshake_unexpected_message", peer.id = %peer_id, ?other);
            }
            false
        }
    }
}

#[cfg(test)]
mod tests;
