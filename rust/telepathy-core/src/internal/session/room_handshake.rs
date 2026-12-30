//! One room member's leg on its session: joins the room controller, relays
//! terminal controls and leaves without stranding latched notifications.

use crate::internal::Result;
use crate::internal::media::EarlyCallState;
use crate::internal::messages::{ProtocolMessage, RoomControl, RoomJoinAdmission, RoomMessage};
use crate::internal::room::RoomIdentity;
use crate::internal::session::Sessions;
use crate::internal::session::{ControlReader, ControlWriter, SessionState};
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
                    if ends_leg(result, session, peer_id) {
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
<<<<<<< HEAD
                    if ends_leg(result, session, peer_id) {
                        break;
=======
                    match result {
                        Ok(ProtocolMessage::Goodbye { reason }) => {
                            info!(event = "room_goodbye_received", peer.id = %peer_id, ?reason);
                            break;
                        }
                        // The member gave up before this side's answer reached it. It never
                        // joined, so no goodbye follows, and its next offer is a new one.
                        Ok(ProtocolMessage::Withdraw { offer_id }) if Some(offer_id) == accepted_offer => {
                            info!(event = "room_offer_withdrawn", peer.id = %peer_id, offer.id = offer_id);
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
>>>>>>> f3138944 (fix(core): let a room member that withdrew its offer leave and join again)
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
/// goodbye, or a transport that failed.
fn ends_leg(result: Result<ProtocolMessage>, session: &SessionState, peer_id: PublicKey) -> bool {
    match result {
        Ok(ProtocolMessage::Goodbye { reason }) => {
            info!(event = "room_goodbye_received", peer.id = %peer_id, ?reason);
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
mod tests {
    use super::*;
    use crate::internal::TelepathyHandle;
    use crate::internal::media::CapturePlan;
    use crate::internal::session::{control_codec, read_message};
    use crate::internal::video::VideoSessions;
    use crate::internal::video::call::tests::iroh_pair;
    use crate::overlay::Overlay;
    use crate::types::{CodecConfig, NetworkConfig, ScreenshareConfig};
    use bytes::Bytes;
    use futures_util::SinkExt;
    use iroh::{Endpoint, PublicKey};
    use speedy::Writable;
    use std::time::{Duration, Instant};
    use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
    use tokio::sync::Notify;
    use tokio::sync::mpsc::{Receiver, channel};
    use tokio::time::timeout;
    use tokio_util::codec::{FramedRead, FramedWrite};
    use tokio_util::sync::CancellationToken;

    /// A published room whose controller is the test.
    struct PublishedRoom {
        handle: TelepathyHandle<MockAudioHost<MockAudioInput, MockAudioOutput>>,
        identity: RoomIdentity,
        controller: Receiver<RoomMessage>,
        capture: Arc<CapturePlan>,
        member: PublicKey,
        connection: Connection,
        /// The member's end of `connection`.
        theirs: Connection,
        _endpoints: (Endpoint, Endpoint),
    }

    impl PublishedRoom {
        async fn new() -> Self {
            let (client, server, theirs, connection) = iroh_pair().await;
            let handle = TelepathyHandle::new(
                MockAudioHost::new(MockAudioInput::default(), 48_000, MockAudioOutput, 48_000),
                &NetworkConfig::default(),
                &ScreenshareConfig::default(),
                &Overlay::default(),
                &CodecConfig::new(false, false, 5.0),
                Arc::new(|_| Box::pin(async { Ok(()) })),
            );
            let member = client.id();
            let members = [member, server.id()];
            let mut join = handle
                .rooms
                .begin_join(&members, &CancellationToken::new())
                .unwrap();
            let identity = join.identity();
            let capture = handle
                .devices
                .plan_room_capture(join.owner())
                .await
                .unwrap();
            let (sender, controller) = channel(32);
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
            Self {
                handle,
                identity,
                controller,
                capture,
                member,
                connection,
                theirs,
                _endpoints: (client, server),
            }
        }
    }

    fn session() -> Arc<SessionState> {
        Arc::new(SessionState::new(VideoSessions::new(
            String::new(),
            unbounded_channel().0,
        )))
    }

    /// The controller has admitted the member and tells the frontend, while the handshake
    /// sees its session stop first.
    #[tokio::test]
    async fn a_member_whose_session_stops_at_its_admission_leaves_the_room() {
        let mut room = PublishedRoom::new().await;
        let session = session();
        let (send, recv) = room.connection.open_bi().await.unwrap();
        let mut send = ControlWriter::new(room.connection.clone(), send);
        let mut recv = ControlReader::new(recv);

        let handshake = room.handle.sessions.room_handshake(
            &mut send,
            &mut recv,
            &room.connection,
            EarlyCallState::new(room.member, room.capture.clone()),
            &session,
            room.identity,
            None,
        );
        let admit = async {
            let Some(RoomMessage::Join {
                admission_sender, ..
            }) = room.controller.recv().await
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
                room.controller.try_recv(),
                Ok(RoomMessage::Leave { peer, connection_id })
                    if peer == room.member && connection_id == room.connection.stable_id()
            ),
            "the room keeps a member whose session is over"
        );
    }

    /// The room has not answered the join, because the member's speaker still opens. The
    /// leave ends that, and the room can have admitted the member just before it.
    #[tokio::test]
    async fn a_member_that_leaves_before_its_admission_leaves_the_room_at_once() {
        for answer in [RoomJoinAdmission::Aborted, RoomJoinAdmission::Admitted] {
            let mut room = PublishedRoom::new().await;
            let session = session();
            let (send, recv) = room.connection.open_bi().await.unwrap();
            let mut send = ControlWriter::new(room.connection.clone(), send);
            let mut recv = ControlReader::new(recv);
            send.enqueue(&ProtocolMessage::KeepAlive).unwrap();
            let (member_send, member_recv) = room.theirs.accept_bi().await.unwrap();
            let mut member_send = FramedWrite::new(member_send, control_codec());
            let mut member_recv = FramedRead::new(member_recv, control_codec());

            let handshake = room.handle.sessions.room_handshake(
                &mut send,
                &mut recv,
                &room.connection,
                EarlyCallState::new(room.member, room.capture.clone()),
                &session,
                room.identity,
            );
            let leave = async {
                let Some(RoomMessage::Join {
                    admission_sender, ..
                }) = room.controller.recv().await
                else {
                    panic!("the member joins first");
                };
                let goodbye = ProtocolMessage::goodbye().write_to_vec().unwrap();
                member_send.send(Bytes::from(goodbye)).await.unwrap();
                let left = timeout(Duration::from_secs(5), room.controller.recv()).await;
                let left = left.expect("the room opens a speaker for a member that left");
                assert!(matches!(
                    left,
                    Some(RoomMessage::Leave { peer, connection_id })
                        if peer == room.member && connection_id == room.connection.stable_id()
                ));
                admission_sender.send(answer).unwrap();
            };
            let (ended, ()) = tokio::join!(handshake, leave);
            ended.unwrap();

            assert!(room.controller.try_recv().is_err(), "the member left twice");
            send.finish().await;
            let first = read_message(&mut member_recv).await;
            assert!(matches!(first, Ok(ProtocolMessage::KeepAlive)));
            let answered = read_message(&mut member_recv).await;
            assert!(answered.is_err(), "the member that left got {answered:?}");
        }
    }

    /// The controller admits the member while the handshake gives up. Whatever the order,
    /// a member that was admitted leaves again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_admission_that_races_with_the_end_of_a_session_is_refused_or_undone() {
        let mut room = PublishedRoom::new().await;
        let (send, recv) = room.connection.open_bi().await.unwrap();
        let mut send = ControlWriter::new(room.connection.clone(), send);
        let mut recv = ControlReader::new(recv);
        for attempt in 0..1_000 {
            let session = session();
            let stop = session.stop_session.clone();
            let mut controller = room.controller;
            let controller = tokio::spawn(async move {
                let Some(RoomMessage::Join {
                    admission_sender, ..
                }) = controller.recv().await
                else {
                    panic!("the member joins first");
                };
                stop.cancel();
                let admit_at = Instant::now() + Duration::from_nanos(200 * (attempt % 200));
                while Instant::now() < admit_at {
                    std::hint::spin_loop();
                }
                let admitted = admission_sender.send(RoomJoinAdmission::Admitted).is_ok();
                (controller, admitted)
            });
            room.handle
                .sessions
                .room_handshake(
                    &mut send,
                    &mut recv,
                    &room.connection,
                    EarlyCallState::new(room.member, room.capture.clone()),
                    &session,
                    room.identity,
                    None,
                )
                .await
                .unwrap();
            let admitted;
            (room.controller, admitted) = controller.await.unwrap();

            let left = matches!(room.controller.try_recv(), Ok(RoomMessage::Leave { .. }));
            assert_eq!(left, admitted, "attempt {attempt}");
        }
    }
}
