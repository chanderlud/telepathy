//! One room member's leg on its session: joins the room controller, relays
//! terminal controls and leaves without stranding latched notifications.

use crate::internal::Result;
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::media::EarlyCallState;
use crate::internal::messages::{ProtocolMessage, RoomControl, RoomJoinAdmission, RoomMessage};
use crate::internal::room::RoomIdentity;
use crate::internal::runtime::TelepathyCore;
use crate::internal::session::{SessionState, read_message, write_message};
use iroh::PublicKey;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::mpsc::unbounded_channel;
use tokio::sync::oneshot;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
use tracing::{debug, info, instrument, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

impl<C, H> TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Manages connection with one room peer
    #[instrument(
        name = "room.handshake",
        skip_all,
        fields(peer.id = %call_state.peer, call.kind = "room")
    )]
    pub(super) async fn room_handshake(
        &self,
        send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
        recv: &mut FramedRead<RecvStream, LengthDelimitedCodec>,
        connection: &Connection,
        call_state: EarlyCallState,
        session: &Arc<SessionState>,
        expected_room: RoomIdentity,
    ) -> Result<()> {
        let peer_id = call_state.peer;
        let connection_id = connection.stable_id();
        let Some((sender, cancel)) = self
            .rooms
            .await_handshake(&session.stop_session, &peer_id, expected_room)
            .await?
        else {
            self.abandon_room_handshake(send, session, &peer_id).await;
            return Ok(());
        };
        let (terminal_sender, mut terminal_receiver) = unbounded_channel();
        let (admission_sender, admission_receiver) = oneshot::channel();
        let mut terminal_controls_open = true;

        let join_sent = select! {
            biased;
            _ = session.stop_session.cancelled() => false,
            _ = cancel.cancelled() => false,
            result = sender.send(RoomMessage::Join {
                connection: connection.clone(),
                state: call_state,
                session_id: session.id,
                terminal_sender,
                admission_sender,
            }) => result.is_ok(),
        };
        if !join_sent {
            self.abandon_room_handshake(send, session, &peer_id).await;
            return Ok(());
        }

        let admitted = select! {
            biased;
            _ = session.stop_session.cancelled() => false,
            _ = cancel.cancelled() => false,
            result = admission_receiver => matches!(result, Ok(RoomJoinAdmission::Admitted)),
        };
        if !admitted {
            self.abandon_room_handshake(send, session, &peer_id).await;
            return Ok(());
        }
        session.complete_room_replacement().await;
        if self.rooms.active_for(&peer_id).await != Some(expected_room) {
            self.abandon_room_handshake(send, session, &peer_id).await;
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
                            _ = write_message(send, &ProtocolMessage::Goodbye { reason }).await;
                            break;
                        }
                        None => {
                            terminal_controls_open = false;
                        }
                    }
                }
                _ = session.stop_session.cancelled() => {
                    info!(event = "room_session_stopped_sending_goodbye", peer.id = %peer_id);
                    _ = write_message(send, &ProtocolMessage::goodbye()).await;
                    break
                }
                _ = cancel.cancelled() => {
                    // try to say goodbye
                    info!(event = "room_cancelled_sending_goodbye", peer.id = %peer_id);
                    _ = write_message(send, &ProtocolMessage::goodbye()).await;
                    break
                }
                result = read_message(recv) => {
                    match result {
                        Ok(ProtocolMessage::Goodbye { reason }) => {
                            info!(event = "room_goodbye_received", peer.id = %peer_id, ?reason);
                            break;
                        }
                        Ok(ProtocolMessage::Chat { .. }) => {
                            // TODO handle chat messages
                        }
                        Err(error) => {
                            warn!(event = "room_transport_error", peer.id = %peer_id, ?error);
                            break;
                        }
                        Ok(other) => {
                            warn!(event = "room_handshake_unexpected_message", peer.id = %peer_id, ?other);
                        }
                    }
                }
            }
        }

        // Discard the start_call permit before releasing the room slot, so it
        // cannot start a direct call against the former room peer.
        discard_stale_room_start_call(session, &peer_id).await;
        // Discard any `reconcile_room_call` permit latched on this session
        // during the handshake. Without this drain, `session_inner` re-launches
        // `negotiate_outgoing_call` against a peer that has already moved on,
        // deadlocking both sessions in a hello_ack_timeout loop. Clearing the
        // generation only on an actual drain avoids dropping a fresh reconcile
        // that races between the two calls.
        if timeout(Duration::ZERO, session.reconcile_room_call.notified())
            .await
            .is_ok()
        {
            debug!(
                event = "room_handshake_discarded_stale_reconcile",
                peer.id = %peer_id
            );
            session.take_room_reconcile_generation();
        }
        session.leave_room(room_generation);
        self.rooms.request_reconcile();

        // sender may already be closed at this point
        _ = sender
            .send(RoomMessage::Leave {
                peer: peer_id,
                connection_id,
            })
            .await;
        Ok(())
    }

    /// Ends a room handshake that never reached the admitted control loop.
    ///
    /// Room notifications carry their generation. Also drain a latched
    /// unscoped start, as on an admitted exit, so the idle session cannot
    /// interpret it as a direct call after teardown. Reconciliation handles
    /// any room that still needs this peer.
    async fn abandon_room_handshake(
        &self,
        send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
        session: &SessionState,
        peer_id: &PublicKey,
    ) {
        _ = write_message(send, &ProtocolMessage::goodbye()).await;
        discard_stale_room_start_call(session, peer_id).await;
        self.rooms.request_reconcile();
    }
}

/// Drains a `SessionState::start_call` permit latched while a room handshake
/// ran. `timeout(Duration::ZERO, ...)` resolves immediately when a permit is
/// stored and is a no-op otherwise.
async fn discard_stale_room_start_call(session: &SessionState, peer_id: &PublicKey) {
    if timeout(Duration::ZERO, session.start_call.notified())
        .await
        .is_ok()
    {
        debug!(
            event = "room_handshake_discarded_stale_start_call",
            peer.id = %peer_id
        );
    }
}
