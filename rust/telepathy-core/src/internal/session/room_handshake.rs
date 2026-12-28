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
            result = &mut admission_receiver => matches!(result, Ok(RoomJoinAdmission::Admitted)),
        };
        let leave = RoomMessage::Leave {
            peer: peer_id,
            connection_id,
        };
        if !admitted {
            // The controller can have admitted the leg just before the session stopped.
            admission_receiver.close();
            if let Ok(RoomJoinAdmission::Admitted) = admission_receiver.try_recv() {
                _ = sender.send(leave).await;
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

        if session.discard_room_reconcile(room_generation) {
            debug!(
                event = "room_handshake_discarded_stale_reconcile",
                peer.id = %peer_id
            );
        }
        session.leave_room(room_generation);
        self.rooms.request_reconcile();

        // sender may already be closed at this point
        _ = sender.send(leave).await;
        Ok(())
    }

    /// Ends a room handshake that never reached the admitted control loop. The idle
    /// session discards stale permits by their generation, so none is drained here.
    pub(super) fn abandon_room_handshake(&self, send: &mut ControlWriter) {
        _ = send.enqueue(&ProtocolMessage::goodbye());
        self.rooms.request_reconcile();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::TelepathyHandle;
    use crate::internal::video::VideoSessions;
    use crate::internal::video::call::tests::iroh_pair;
    use crate::overlay::Overlay;
    use crate::types::{CodecConfig, NetworkConfig, ScreenshareConfig};
    use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
    use tokio::sync::{Notify, mpsc::channel};
    use tokio_util::sync::CancellationToken;

    /// The controller has admitted the member and tells the frontend, while the handshake
    /// sees its session stop first.
    #[tokio::test]
    async fn a_member_whose_session_stops_at_its_admission_leaves_the_room() {
        let (client, server, _outbound, connection) = iroh_pair().await;
        let handle = TelepathyHandle::new(
            MockAudioHost::new(MockAudioInput::default(), 48_000, MockAudioOutput, 48_000),
            &NetworkConfig::default(),
            &ScreenshareConfig::default(),
            &Overlay::default(),
            &CodecConfig::new(false, false, 5.0),
            Arc::new(|_| Box::pin(async { Ok(()) })),
        );
        let members = [client.id(), server.id()];
        let operation = CancellationToken::new();
        let mut join = handle.rooms.begin_join(&members, &operation).unwrap();
        let room = join.identity();
        let capture = handle
            .devices
            .plan_room_capture(join.owner())
            .await
            .unwrap();
        let (sender, mut controller) = channel(32);
        join.controller_spawned();
        join.publish(
            sender,
            CancellationToken::new(),
            Arc::new(Notify::new()),
            capture.clone(),
        )
        .await
        .unwrap()
        .stop_previous();
        let session = Arc::new(SessionState::new(VideoSessions::new(
            String::new(),
            unbounded_channel().0,
        )));
        let (send, recv) = connection.open_bi().await.unwrap();
        let mut send = ControlWriter::new(connection.clone(), send);
        let mut recv = ControlReader::new(recv);

        let handshake = handle.sessions.room_handshake(
            &mut send,
            &mut recv,
            &connection,
            EarlyCallState::new(client.id(), capture),
            &session,
            room,
        );
        let admit = async {
            let Some(RoomMessage::Join {
                admission_sender, ..
            }) = controller.recv().await
            else {
                panic!("the member joins first");
            };
            session.stop_session.cancel();
            admission_sender.send(RoomJoinAdmission::Admitted).unwrap();
        };
        let (ended, ()) = tokio::join!(handshake, admit);
        ended.unwrap();

        assert!(
            matches!(
                controller.try_recv(),
                Ok(RoomMessage::Leave { peer, connection_id })
                    if peer == client.id() && connection_id == connection.stable_id()
            ),
            "the room keeps a member whose session is over"
        );
    }
}
