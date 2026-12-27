//! One room member's leg on its session: joins the room controller, relays
//! terminal controls and leaves without stranding latched notifications.

use crate::internal::Result;
use crate::internal::media::EarlyCallState;
use crate::internal::messages::{ProtocolMessage, RoomControl, RoomJoinAdmission, RoomMessage};
use crate::internal::room::RoomIdentity;
use crate::internal::session::Sessions;
use crate::internal::session::{ControlReader, ControlWriter, SessionState};
use iroh::endpoint::Connection;
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::mpsc::unbounded_channel;
use tokio::sync::oneshot;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tracing::{debug, info, instrument, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

impl<H> Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    #[instrument(
        name = "room.handshake",
        skip_all,
        fields(peer.id = %call_state.peer, call.kind = "room")
    )]
    pub(super) async fn room_handshake(
        &self,
        send: &mut ControlWriter,
        recv: &mut ControlReader,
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
            self.abandon_room_handshake(send);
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
            self.abandon_room_handshake(send);
            return Ok(());
        }

        let admitted = select! {
            biased;
            _ = session.stop_session.cancelled() => false,
            _ = cancel.cancelled() => false,
            result = admission_receiver => matches!(result, Ok(RoomJoinAdmission::Admitted)),
        };
        if !admitted {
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
                            if session.unexpected_messages.may_log() {
                                warn!(event = "room_handshake_unexpected_message", peer.id = %peer_id, ?other);
                            }
                        }
                    }
                }
            }
        }

        // Discard a reconcile permit latched during the handshake. Otherwise the idle
        // loop negotiates again with a peer that has moved on, and both sessions time out
        // in a loop. The generation is cleared only with an actual permit, so that a
        // fresh reconcile is not dropped.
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

    /// Ends a room handshake that never reached the admitted control loop. The idle
    /// session discards stale permits by their generation, so none is drained here.
    pub(super) fn abandon_room_handshake(&self, send: &mut ControlWriter) {
        _ = send.enqueue(&ProtocolMessage::goodbye());
        self.rooms.request_reconcile();
    }
}
