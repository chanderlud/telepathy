//! One endpoint and all the work that must finish before the next bind.
use crate::internal::call::session_stopped_notice;
use crate::internal::directory::{CurrentDirectory, DirectoryHandle};
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::runtime::{
    JoinHandle, PeerScope, RuntimeSnapshot,
    room_dials::{RoomDialEvent, RoomDialScheduler},
    spawn_task,
};
use crate::internal::session::Sessions;
use crate::internal::{Result, callbacks::CoreCallbacks, error::ErrorKind};
use crate::types::{CallState, ManagerState};
use futures_util::{StreamExt, stream::FuturesUnordered};
use iroh::endpoint::Incoming;
use iroh::{Endpoint, PublicKey};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};
use telepathy_audio::devices::AudioHost;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, interval};
use tokio::{
    select,
    sync::{
        OwnedSemaphorePermit, Semaphore,
        mpsc::{Receiver, Sender, channel},
    },
};
use tokio_util::sync::CancellationToken;
use tracing::{Instrument, debug, error, info, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::interval};

const ROOM_DIAL_RECONCILE_INTERVAL: Duration = Duration::from_secs(1);
/// Incoming connections that may be in their handshake at once. Nobody is known
/// before it completes, so later connections wait in the transport: refusing them
/// would let strangers that stall their handshakes turn contacts away.
const MAX_INCOMING_HANDSHAKES: usize = 64;

/// All three workers can become the session task. A join reports the end
/// of that whole lifetime, even when a handshake fails before publication.
enum WorkerExit {
    Incoming,
    Direct(PublicKey, u64),
    Room(RoomDialEvent),
}

/// The next incoming connection, taken once there is room for its handshake.
async fn next_incoming(
    endpoint: &Endpoint,
    handshakes: &Arc<Semaphore>,
) -> (OwnedSemaphorePermit, Option<Incoming>) {
    let handshake = Arc::clone(handshakes)
        .acquire_owned()
        .await
        .expect("nothing closes the semaphore");
    (handshake, endpoint.accept().await)
}

pub(super) struct Iteration<'a, C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    sessions: &'a Sessions<C, H>,
    directories: &'a CurrentDirectory,
    endpoint: Endpoint,
    scope: CancellationToken,
    /// This iteration's session directory. Every worker holds this handle, so
    /// a late completion can only reach the iteration that started it.
    directory: DirectoryHandle,
    directory_task: Option<JoinHandle<()>>,
    handshakes: Arc<Semaphore>,
    workers: FuturesUnordered<JoinHandle<WorkerExit>>,
    direct_dials: HashSet<PublicKey>,
    /// The attempt each running direct dial completes when it exits.
    in_flight_attempts: HashMap<PublicKey, u64>,
    /// Starts submitted while a dial for an earlier attempt of the same peer
    /// was still running, which happens after the peer was removed and added
    /// back. Launched once that worker exits; it completes only its own attempt.
    redials: HashMap<PublicKey, u64>,
    room_dials: RoomDialScheduler,
}

impl<'a, C, H> Iteration<'a, C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(super) fn new(
        sessions: &'a Sessions<C, H>,
        directories: &'a CurrentDirectory,
        endpoint: Endpoint,
        scope: CancellationToken,
    ) -> Self {
        // The previous iteration closed its directory before its endpoint, so
        // this one starts from an empty directory.
        let (directory, task) =
            DirectoryHandle::new(sessions.call_slot.clone(), Arc::clone(&sessions.audio));
        let directory_task = spawn_task(task.run());
        directories.install(&directory);
        Self {
            sessions,
            directories,
            endpoint,
            scope,
            directory,
            directory_task: Some(directory_task),
            handshakes: Arc::new(Semaphore::new(MAX_INCOMING_HANDSHAKES)),
            workers: FuturesUnordered::new(),
            direct_dials: HashSet::new(),
            in_flight_attempts: HashMap::new(),
            redials: HashMap::new(),
            room_dials: RoomDialScheduler::default(),
        }
    }

    pub(super) async fn run(
        mut self,
        target: &RuntimeSnapshot,
        states: &FrontendEvents,
    ) -> Result<()> {
        // A failed preload, readiness update or worker join follows the same
        // drain path as a requested restart. Never return early with live work.
        let (queue, mut starts) = channel(super::START_QUEUE_CAPACITY);
        let result = self.serve(queue, &mut starts, target, states).await;
        self.sessions.runtime.withdraw();
        starts.close();
        let cleanup = self.drain(states).await;
        result.and(cleanup)
    }

    async fn serve(
        &mut self,
        queue: Sender<(PublicKey, u64)>,
        starts: &mut Receiver<(PublicKey, u64)>,
        target: &RuntimeSnapshot,
        states: &FrontendEvents,
    ) -> Result<()> {
        let runtime = &self.sessions.runtime;
        self.sessions.audio.reset_peer_output_volumes()?;
        let mut timer = interval(ROOM_DIAL_RECONCILE_INTERVAL);
        timer.tick().await;

        // Record every preload attempt before releasing readiness waiters.
        for peer in target.dial_targets() {
            if self.scope.is_cancelled() || runtime.stop_manager.is_cancelled() {
                return Ok(());
            }
            self.dial(peer, None).await;
        }
        if self.scope.is_cancelled()
            || runtime.stop_manager.is_cancelled()
            || !runtime.mark_runtime_applied(target.revision, queue, self.directory.clone())?
        {
            return Ok(());
        }
        states.emit_until(ManagerState::Active, self.scope.clone());

        loop {
            select! {
                biased;
                _ = runtime.stop_manager.cancelled() => return Ok(()),
                _ = self.scope.cancelled() => return Ok(()),
                // The directory only exits on its own if a turn panicked.
                _ = self.directory.exited() => {
                    error!(event = "session_directory_exited");
                    return Err(ErrorKind::SessionDirectoryStopped.into());
                }
                Some(result) = self.workers.next() => {
                    // A panic may have left a published session without a reader.
                    // Drain the iteration before retrying with a new endpoint.
                    match result? {
                        WorkerExit::Incoming => continue,
                        WorkerExit::Direct(peer, id) => {
                            self.direct_dials.remove(&peer);
                            self.in_flight_attempts.remove(&peer);
                            self.directory.complete_direct_attempt(peer, id).await;
                            if let Some(next) = self.redials.remove(&peer) {
                                self.dial(peer, Some(next)).await;
                            }
                        }
                        WorkerExit::Room(event) => self.room_dials.complete(event, Instant::now()),
                    }
                }
                (handshake, Some(incoming)) = next_incoming(&self.endpoint, &self.handshakes) => {
                    info!(event = "incoming_connection", remote_addr = ?incoming.remote_addr());
                    match incoming.accept() {
                        Ok(accepting) => {
                            let sessions = self.sessions.clone();
                            let scope = self.scope.clone();
                            let directory = self.directory.clone();
                            self.workers.push(spawn_task(async move {
                                sessions
                                    .accept_incoming_session(accepting, handshake, scope, directory)
                                    .await;
                                WorkerExit::Incoming
                            }.in_current_span()));
                        }
                        Err(error) => warn!(event = "accept_incoming_failed", error = %error),
                    }
                    continue;
                }
                _ = self.sessions.rooms.reconcile_requested() => {}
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
            && !self.directory.is_current_direct_attempt(peer, id).await
        {
            debug!(event = "dial_ignored_stale_attempt", peer.id = %peer, attempt_id = id);
            return;
        }
        if peer == self.endpoint.id() {
            debug!(event = "dial_ignored_self", peer.id = %peer);
        } else if self.directory.report_session_again(peer).await {
            // The frontend asked for a contact it is already connected to. It hears
            // where that session runs once more, as its answer.
            warn!(event = "ignored_redundant_outgoing", peer.id = %peer);
        } else if self.room_dials.is_in_flight(peer) {
            debug!(event = "dial_coalesced_room_in_flight", peer.id = %peer);
        } else {
            if self.scope.is_cancelled() || self.sessions.runtime.stop_manager.is_cancelled() {
                return;
            }
            if self.direct_dials.contains(&peer) {
                if let Some(id) = submitted
                    && self.in_flight_attempts.get(&peer) != Some(&id)
                {
                    debug!(event = "dial_deferred_behind_retiring_worker", peer.id = %peer, attempt_id = id);
                    self.redials.insert(peer, id);
                } else {
                    debug!(event = "dial_coalesced_in_flight", peer.id = %peer);
                }
                return;
            }
            // A removal since the dial was queued or preloaded retires it.
            let Some(peer_scope) = self.sessions.runtime.desired_peer_scope(peer) else {
                debug!(event = "dial_ignored_removed_contact", peer.id = %peer);
                if let Some(id) = submitted {
                    self.directory.complete_direct_attempt(peer, id).await;
                }
                return;
            };
            self.direct_dials.insert(peer);
            debug!(event = "dial_initial", peer.id = %peer);
            let id = match submitted {
                Some(id) => id,
                None => self.directory.begin_direct_attempt(peer).await,
            };
            self.in_flight_attempts.insert(peer, id);
            self.spawn_direct(peer, id, peer_scope);
            return;
        }
        if let Some(id) = submitted {
            self.directory.complete_direct_attempt(peer, id).await;
        }
    }

    fn spawn_direct(&self, peer: PublicKey, id: u64, peer_scope: PeerScope) {
        let sessions = self.sessions.clone();
        let endpoint = self.endpoint.clone();
        let scope = self.scope.clone();
        let directory = self.directory.clone();
        self.workers.push(spawn_task(async move {
            sessions
                .open_session(peer, endpoint, scope, peer_scope, directory)
                .await;
            WorkerExit::Direct(peer, id)
        }));
    }

    async fn reconcile_room_dials(&mut self) {
        let desired = self.sessions.rooms.dial_targets(&self.endpoint.id()).await;
        // Without a live room there is nothing to dial or rearm: drop any room
        // dials and return before touching the session map. This runs on the
        // manager loop every second, so reading the map here would stop the loop
        // from accepting incoming connections whenever a session-map writer is
        // active, even though no room needs the result.
        let Some((room_generation, peers)) = &desired else {
            self.room_dials.cancel_all();
            return;
        };
        let sessions = self.directory.sessions().await;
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
            let outbound_generation = self.directory.begin_outbound_attempt(launch.peer).await;
            // The scheduler stops charging capacity once a session is visible.
            // The worker join still carries the exact launch for retry accounting.
            let event = RoomDialEvent {
                peer: launch.peer,
                room_generation: launch.room_generation,
                attempt_id: launch.attempt_id,
            };
            let sessions = self.sessions.clone();
            let endpoint = self.endpoint.clone();
            let scope = self.scope.clone();
            let directory = self.directory.clone();
            self.workers.push(spawn_task(async move {
                sessions
                    .open_room_session(launch, outbound_generation, endpoint, scope, directory)
                    .await;
                WorkerExit::Room(event)
            }));
        }
    }

    async fn drain(mut self, states: &FrontendEvents) -> Result<()> {
        debug!(event = "manager_teardown_start");
        self.scope.cancel();
        self.room_dials.cancel_all();
        self.sessions.rooms.revoke_admission();
        // One directory turn tells the frontend the manager stopped, detaches and
        // signals every session and rejects new admissions. The directory keeps
        // serving cleanup until the workers that depend on it have joined.
        let events = states.clone();
        let detached = self
            .directory
            .drain(move || events.emit(ManagerState::Stopped))
            .await;
        for session in detached.sessions {
            session.teardown().await;
        }
        if detached.call_ended {
            let (message, remote) = session_stopped_notice();
            states.call_state(CallState::CallEnded(message, remote));
        }
        self.sessions.rooms.reset_active().await;
        let mut result = Ok(());
        while let Some(join) = self.workers.next().await {
            if let Err(error) = join {
                error!(event = "manager_task_join_failed", error = %error);
                result = result.and(Err(error.into()));
            }
        }
        debug!(event = "manager_session_handles_joined");
        self.directory.close().await;
        if let Some(task) = self.directory_task.take()
            && let Err(error) = task.await
        {
            error!(event = "session_directory_join_failed", error = %error);
            result = result.and(Err(error.into()));
        }
        self.directories.withdraw(&self.directory);
        debug!(event = "session_directory_closed");
        self.endpoint.close().await;
        debug!(event = "endpoint_closed");
        result
    }
}
