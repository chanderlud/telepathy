use super::studio::{InUse, Studio};
use super::wait_until;
use crate::engine::media::{StatisticsCollectorState, devices::OutputHelper};
use crate::engine::room::timeout;
use crate::engine::session::messages::{RoomControl, RoomJoinAdmission, RoomMessage};
use crate::types::CallState;
use iroh::PublicKey;
use iroh::endpoint::Connection;
use tokio::sync::{
    mpsc::{UnboundedSender, unbounded_channel},
    oneshot,
};
use tokio_util::sync::CancellationToken;

use crate::engine::TelepathyHandle;
use crate::engine::call::slot::CallSlotState;
use crate::engine::directory::DirectoryHandle;
use crate::engine::media::{CapturePlan, EarlyCallState};
use crate::engine::session::SessionState;
use crate::engine::tests::iroh_pair;
use crate::engine::video::VideoSessions;
use crate::overlay::Overlay;
use crate::types::{CodecConfig, CoreEvent, NetworkConfig, ScreenshareConfig};
use iroh::Endpoint;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::{Sender, UnboundedReceiver};

/// A member with a session, whose handshake the test plays.
pub(in crate::engine::room) struct Member {
    pub(in crate::engine::room) id: PublicKey,
    pub(super) session: Arc<SessionState>,
    pub(super) theirs: Connection,
    pub(in crate::engine::room) ours: Connection,
    _endpoints: (Endpoint, Endpoint),
}

impl Member {
    pub(in crate::engine::room) async fn new() -> Self {
        let (client, server, theirs, ours) = iroh_pair().await;
        Self {
            id: client.id(),
            session: Arc::new(SessionState::new(VideoSessions::new(
                String::new(),
                unbounded_channel().0,
            ))),
            theirs,
            ours,
            _endpoints: (client, server),
        }
    }
}

/// The handshake's side of a leg.
pub(super) struct Leg {
    controls: UnboundedReceiver<RoomControl>,
    pub(super) admission: oneshot::Receiver<RoomJoinAdmission>,
}

impl Leg {
    pub(super) async fn admitted(mut self) -> UnboundedReceiver<RoomControl> {
        let admission = timeout(Duration::from_secs(5), &mut self.admission).await;
        assert_eq!(admission.unwrap(), Ok(RoomJoinAdmission::Admitted));
        self.controls
    }

    pub(super) async fn refused(mut self) {
        let admission = timeout(Duration::from_secs(5), &mut self.admission).await;
        assert_eq!(admission.unwrap(), Ok(RoomJoinAdmission::Aborted));
    }
}

/// A joined room.
pub(super) struct Room {
    pub(super) handle: TelepathyHandle<Studio>,
    states: Arc<Mutex<Vec<String>>>,
    pub(super) operation: CancellationToken,
    controller: Sender<RoomMessage>,
    capture: Arc<CapturePlan>,
}

impl Room {
    pub(super) async fn open(studio: &Studio, members: &[Member]) -> Self {
        Self::open_with(studio, members, |_| {}).await
    }

    /// The frontend runs `on_state` when it hears a state.
    pub(super) async fn open_with(
        studio: &Studio,
        members: &[Member],
        on_state: impl Fn(&CallState) + Send + Sync + 'static,
    ) -> Self {
        let states = Arc::new(Mutex::new(Vec::new()));
        let handle = handle(studio, &states, on_state);
        let (directory, task) =
            DirectoryHandle::new(handle.call_slot.clone(), Arc::clone(&handle.audio));
        tokio::spawn(task.run());
        handle
            .directories
            .install(&directory, members[0].ours.remote_id());
        for member in members {
            let scopes = [(); 3].map(|()| CancellationToken::new());
            let session = Arc::clone(&member.session);
            directory.admit(member.id, session, true, scopes).await;
        }
        let operation = CancellationToken::new();
        let ids = members.iter().map(|member| member.id.to_string()).collect();
        handle.room_joins.join(ids, &operation).await.unwrap();
        let first = &members[0].id;
        let room = handle.rooms.active_for(first).await.unwrap();
        let published = handle.rooms.await_handshake(&operation, first, room).await;
        let (controller, _) = published.unwrap().unwrap();
        let owner = handle.call_slot.snapshot().id();
        let capture = handle.devices.plan_room_capture(owner).await.unwrap();
        Self {
            handle,
            states,
            operation,
            controller,
            capture,
        }
    }

    pub(super) async fn join(&self, member: &Member) -> Leg {
        let (admission_sender, admission) = oneshot::channel();
        let (terminal_sender, controls) = unbounded_channel();
        self.send_join(member, terminal_sender, admission_sender)
            .await;
        Leg {
            controls,
            admission,
        }
    }

    pub(super) async fn send_join(
        &self,
        member: &Member,
        terminal_sender: UnboundedSender<RoomControl>,
        admission_sender: oneshot::Sender<RoomJoinAdmission>,
    ) {
        let message = self.join_of(member, terminal_sender, admission_sender);
        self.controller.send(message).await.unwrap();
    }

    fn join_of(
        &self,
        member: &Member,
        terminal_sender: UnboundedSender<RoomControl>,
        admission_sender: oneshot::Sender<RoomJoinAdmission>,
    ) -> RoomMessage {
        RoomMessage::Join {
            connection: member.ours.clone(),
            state: EarlyCallState {
                peer: member.id,
                capture: self.capture.clone(),
                remote_configuration: self.capture.header().clone(),
            },
            session_id: member.session.id(),
            statistics: member.session.statistics.clone(),
            terminal_sender,
            admission_sender,
        }
    }

    /// A speaker that is open already. Its close runs on the device thread behind
    /// the speakers that the room has asked for by then, so that once it has closed,
    /// their openings are complete.
    pub(super) async fn earlier_stream(&self, member: &Member) -> OutputHelper<InUse> {
        let levels = StatisticsCollectorState::new(None);
        let (end, errors) = (Arc::default(), unbounded_channel().0);
        let opening = self
            .handle
            .devices
            .setup_output(member.id, 48_000.0, true, &levels, end, errors);
        opening.await.unwrap()
    }

    /// Like [`Self::join`], without giving the controller a turn.
    pub(super) fn queue_join(&self, member: &Member) -> Leg {
        let (admission_sender, admission) = oneshot::channel();
        let (terminal_sender, controls) = unbounded_channel();
        let message = self.join_of(member, terminal_sender, admission_sender);
        self.controller.try_send(message).ok().unwrap();
        Leg {
            controls,
            admission,
        }
    }

    pub(super) async fn leave(&self, member: &Member) {
        self.controller.send(leave_of(member)).await.unwrap();
    }

    /// Like [`Self::leave`], without giving the controller a turn.
    pub(super) fn queue_leave(&self, member: &Member) {
        self.controller.try_send(leave_of(member)).ok().unwrap();
    }

    pub(super) fn heard(&self) -> Vec<String> {
        self.states.lock().unwrap().clone()
    }

    /// The frontend hears why the room ended, and a call can start again.
    pub(super) async fn ended_with(&self, reason: &str) {
        wait_until("the room to end", || self.is_over()).await;
        self.handle.events.flush_invocations().await;
        let heard = self.heard();
        let ends = heard.iter().filter(|state| state.starts_with("CallEnded"));
        let expected = format!("{:?}", CallState::CallEnded(reason.into(), false));
        assert_eq!(ends.collect::<Vec<_>>(), [&expected]);
    }

    pub(super) fn is_over(&self) -> bool {
        self.handle.call_slot.current() == CallSlotState::Idle
    }
}

pub(in crate::engine::room) fn handle(
    studio: &Studio,
    states: &Arc<Mutex<Vec<String>>>,
    on_state: impl Fn(&CallState) + Send + Sync + 'static,
) -> TelepathyHandle<Studio> {
    let states = Arc::clone(states);
    TelepathyHandle::new(
        studio.clone(),
        &NetworkConfig::default(),
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &CodecConfig::new(false, false, 5.0),
        Arc::new(move |event| {
            if let CoreEvent::Call { state, .. } = event {
                on_state(&state);
                states.lock().unwrap().push(format!("{state:?}"));
            }
            Box::pin(async { Ok(()) })
        }),
    )
}

pub(super) fn leave_of(member: &Member) -> RoomMessage {
    RoomMessage::Leave {
        peer: member.id,
        connection_id: member.ours.stable_id(),
    }
}
