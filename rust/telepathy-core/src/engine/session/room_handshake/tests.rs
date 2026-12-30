use super::*;
use crate::engine::TelepathyHandle;
use crate::engine::media::CapturePlan;
use crate::engine::session::{control_codec, read_message};
use crate::engine::video::VideoSessions;
use crate::engine::video::call::tests::iroh_pair;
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
    const OFFER: u64 = 7;
    let withdrawal = || ProtocolMessage::Withdraw { offer_id: OFFER };
    for (farewell, answer) in [
        (ProtocolMessage::goodbye(), RoomJoinAdmission::Aborted),
        (ProtocolMessage::goodbye(), RoomJoinAdmission::Admitted),
        (withdrawal(), RoomJoinAdmission::Aborted),
        (withdrawal(), RoomJoinAdmission::Admitted),
    ] {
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
            Some(OFFER),
        );
        let leave = async {
            let Some(RoomMessage::Join {
                admission_sender, ..
            }) = room.controller.recv().await
            else {
                panic!("the member joins first");
            };
            let farewell = farewell.write_to_vec().unwrap();
            member_send.send(Bytes::from(farewell)).await.unwrap();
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
