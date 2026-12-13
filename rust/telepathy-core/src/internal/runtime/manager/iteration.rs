//! One endpoint and all the work that must finish before the next bind.
use crate::internal::runtime::{
    JoinHandle, RuntimeSnapshot, TelepathyCore,
    manager_states::ManagerStates,
    room_dials::{RoomDialEvent, RoomDialScheduler},
    spawn_task,
};
use crate::internal::{Result, callbacks::CoreCallbacks};
use crate::types::ManagerState;
use futures_util::{StreamExt, stream::FuturesUnordered};
use iroh::{Endpoint, PublicKey};
use std::{collections::HashSet, time::Duration};
use telepathy_audio::devices::AudioHost;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, interval};
use tokio::{
    select,
    sync::mpsc::{Receiver, Sender, channel},
};
use tokio_util::sync::CancellationToken;
use tracing::{Instrument, debug, error, info, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::interval};

const ROOM_DIAL_RECONCILE_INTERVAL: Duration = Duration::from_secs(1);

/// All three workers can become the session task. A join reports the end
/// of that whole lifetime, even when a handshake fails before publication.
enum WorkerExit {
    Incoming,
    Direct(PublicKey, u64),
    Room(RoomDialEvent),
}

pub(super) struct Iteration<'a, C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    core: &'a TelepathyCore<C, H>,
    endpoint: Endpoint,
    scope: CancellationToken,
    workers: FuturesUnordered<JoinHandle<WorkerExit>>,
    direct_dials: HashSet<PublicKey>,
    room_dials: RoomDialScheduler,
}

impl<'a, C, H> Iteration<'a, C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(super) fn new(
        core: &'a TelepathyCore<C, H>,
        endpoint: Endpoint,
        scope: CancellationToken,
    ) -> Self {
        Self {
            core,
            endpoint,
            scope,
            workers: FuturesUnordered::new(),
            direct_dials: HashSet::new(),
            room_dials: RoomDialScheduler::default(),
        }
    }

    pub(super) async fn run(
        mut self,
        target: &RuntimeSnapshot,
        states: &ManagerStates,
    ) -> Result<()> {
        // A failed preload, readiness update or worker join follows the same
        // drain path as a requested restart. Never return early with live work.
        let (queue, mut starts) = channel(super::START_QUEUE_CAPACITY);
        let result = self.serve(queue, &mut starts, target, states).await;
        self.core.core_state.runtime.withdraw();
        starts.close();
        let cleanup = self.drain(states).await;
        result.and(cleanup)
    }

    async fn serve(
        &mut self,
        queue: Sender<(PublicKey, u64)>,
        starts: &mut Receiver<(PublicKey, u64)>,
        target: &RuntimeSnapshot,
        states: &ManagerStates,
    ) -> Result<()> {
        let runtime = &self.core.core_state.runtime;
        self.core.reset_sessions().await;
        self.core.core_state.audio.reset_peer_output_volumes()?;
        let mut timer = interval(ROOM_DIAL_RECONCILE_INTERVAL);
        timer.tick().await;

        // Record every preload attempt before releasing readiness waiters.
        for contact in &target.contacts {
            if self.scope.is_cancelled() || runtime.stop_manager.is_cancelled() {
                return Ok(());
            }
            self.dial(contact.peer_id, None).await;
        }
        if self.scope.is_cancelled()
            || runtime.stop_manager.is_cancelled()
            || !runtime.mark_runtime_applied(target.revision, queue)?
        {
            return Ok(());
        }
        states.emit_until(ManagerState::Active, self.scope.clone());

        loop {
            select! {
                biased;
                _ = runtime.stop_manager.cancelled() => return Ok(()),
                _ = self.scope.cancelled() => return Ok(()),
                Some(result) = self.workers.next() => {
                    // A panic may have left a published session without a reader.
                    // Drain the iteration before retrying with a new endpoint.
                    match result? {
                        WorkerExit::Incoming => continue,
                        WorkerExit::Direct(peer, id) => {
                            self.direct_dials.remove(&peer);
                            self.core.directory.complete_direct_attempt(peer, id).await;
                        }
                        WorkerExit::Room(event) => self.room_dials.complete(event, Instant::now()),
                    }
                }
                Some(incoming) = self.endpoint.accept() => {
                    info!(event = "incoming_connection", remote_addr = ?incoming.remote_addr());
                    match incoming.accept() {
                        Ok(accepting) => {
                            let core = self.core.clone();
                            let scope = self.scope.clone();
                            self.workers.push(spawn_task(async move {
                                core.accept_incoming_session(accepting, scope).await;
                                WorkerExit::Incoming
                            }.in_current_span()));
                        }
                        Err(error) => warn!(event = "accept_incoming_failed", error = %error),
                    }
                    continue;
                }
                _ = self.core.rooms.reconcile_requested() => {}
                _ = timer.tick() => {}
                Some((peer, id)) = starts.recv() => {
                    self.dial(peer, Some(id)).await;
                    continue;
                }
            }
            self.reconcile_room_dials().await;
        }
    }

    /// Preload supplies no ID. A queued request already owns an attempt,
    /// possibly the same one a running worker is responsible for completing.
    async fn dial(&mut self, peer: PublicKey, submitted: Option<u64>) {
        if let Some(id) = submitted
            && !self
                .core
                .directory
                .is_current_direct_attempt(peer, id)
                .await
        {
            debug!(event = "dial_ignored_stale_attempt", peer.id = %peer, attempt_id = id);
            return;
        }
        if peer == self.endpoint.id() {
            debug!(event = "dial_ignored_self", peer.id = %peer);
        } else if self.core.session_id(&peer).await.is_some() {
            warn!(event = "ignored_redundant_outgoing", peer.id = %peer);
        } else if self.room_dials.is_in_flight(peer) {
            debug!(event = "dial_coalesced_room_in_flight", peer.id = %peer);
        } else {
            if self.scope.is_cancelled() || self.core.core_state.runtime.stop_manager.is_cancelled()
            {
                return;
            }
            if !self.direct_dials.insert(peer) {
                debug!(event = "dial_coalesced_in_flight", peer.id = %peer);
                return;
            }
            debug!(event = "dial_initial", peer.id = %peer);
            let id = match submitted {
                Some(id) => id,
                None => self.core.directory.begin_direct_attempt(peer).await,
            };
            self.spawn_direct(peer, id);
            return;
        }
        if let Some(id) = submitted {
            self.core.directory.complete_direct_attempt(peer, id).await;
        }
    }

    fn spawn_direct(&self, peer: PublicKey, id: u64) {
        let core = self.core.clone();
        let endpoint = self.endpoint.clone();
        let scope = self.scope.clone();
        self.workers.push(spawn_task(async move {
            core.open_session(peer, endpoint, scope).await;
            WorkerExit::Direct(peer, id)
        }));
    }

    async fn reconcile_room_dials(&mut self) {
        let desired = self.core.rooms.dial_targets(&self.endpoint.id()).await;
        // Without a live room there is nothing to dial or rearm: drop any room
        // dials and return before touching the session map. This runs on the
        // manager loop every second, so reading the map here would stop the loop
        // from accepting incoming connections whenever a session-map writer is
        // active, even though no room needs the result.
        let Some((room_generation, peers)) = &desired else {
            self.room_dials.cancel_all();
            return;
        };
        let sessions = self.core.directory.sessions().await;
        let active_sessions: HashSet<_> = sessions.iter().map(|(peer, _)| *peer).collect();
        let admitted_sessions: HashSet<_> = sessions
            .iter()
            .filter_map(|(peer, state)| {
                (peers.contains(peer) && state.is_admitted_to_room(*room_generation))
                    .then_some(*peer)
            })
            .collect();
        for (peer, state) in &sessions {
            if peers.contains(peer)
                && !admitted_sessions.contains(peer)
                && self
                    .room_dials
                    .rearm(*peer, *room_generation, Instant::now())
            {
                state.notify_room_reconcile(*room_generation);
            }
        }
        self.room_dials.reconcile(
            desired,
            &admitted_sessions,
            &active_sessions,
            Instant::now(),
        );

        for launch in self
            .room_dials
            .take_ready(Instant::now(), &self.direct_dials)
        {
            let outbound_generation = self
                .core
                .directory
                .begin_outbound_attempt(launch.peer)
                .await;
            // The scheduler stops charging capacity once a session is visible.
            // The worker join still carries the exact launch for retry accounting.
            let event = RoomDialEvent {
                peer: launch.peer,
                room_generation: launch.room_generation,
                attempt_id: launch.attempt_id,
            };
            let core = self.core.clone();
            let endpoint = self.endpoint.clone();
            let scope = self.scope.clone();
            self.workers.push(spawn_task(async move {
                core.open_room_session(launch, outbound_generation, endpoint, scope)
                    .await;
                WorkerExit::Room(event)
            }));
        }
    }

    async fn drain(mut self, states: &ManagerStates) -> Result<()> {
        debug!(event = "manager_teardown_start");
        self.scope.cancel();
        self.room_dials.cancel_all();
        self.core.rooms.revoke_admission();
        states.emit(ManagerState::Stopped);
        self.core.reset_sessions().await;
        self.core.rooms.reset_active().await;
        let mut result = Ok(());
        while let Some(join) = self.workers.next().await {
            if let Err(error) = join {
                error!(event = "manager_task_join_failed", error = %error);
                result = result.and(Err(error.into()));
            }
        }
        debug!(event = "manager_session_handles_joined");
        self.endpoint.close().await;
        debug!(event = "endpoint_closed");
        result
    }
}
