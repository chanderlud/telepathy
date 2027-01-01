//! One endpoint and all the work that must finish before the next bind.
use crate::engine::directory::{CurrentDirectory, DirectoryHandle};
use crate::engine::frontend_events::FrontendEvents;
use crate::engine::runtime::{
    JoinHandle, PeerScope, RuntimeSnapshot,
    room_dials::{RoomDialEvent, RoomDialScheduler},
    spawn_task,
};
use crate::engine::session::Sessions;
use crate::engine::{Result, error::ErrorKind};
use crate::types::ManagerState;
use futures_util::{StreamExt, stream::FuturesUnordered};
use iroh::endpoint::{ConnectionError, Incoming};
use iroh::{Endpoint, PublicKey};
use noq_proto::TransportErrorCode;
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
/// Incoming connections that may be in their handshake at once. Later ones wait in the
/// transport, because refusing them would let strangers that stall turn contacts away.
const MAX_INCOMING_HANDSHAKES: usize = 64;

/// All three workers can become the session task. A join reports the end
/// of that whole lifetime, even when a handshake fails before publication.
enum WorkerExit {
    Incoming,
    Direct(PublicKey),
    Room(RoomDialEvent),
}

/// A direct dial whose worker has not exited.
struct RunningDial {
    /// The attempt that ends when the dial lands or fails.
    attempt: u64,
    /// A start submitted after this dial's attempt ended. It is launched once the worker
    /// exits.
    redial: Option<u64>,
}

pub(super) struct Iteration<'a, H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    sessions: &'a Sessions<H>,
    directories: &'a CurrentDirectory,
    endpoint: Endpoint,
    scope: CancellationToken,
    /// This iteration's session directory. Every worker holds this handle, so
    /// a late completion can only reach the iteration that started it.
    directory: DirectoryHandle,
    directory_task: Option<JoinHandle<()>>,
    handshakes: Arc<Semaphore>,
    rejected_initials: u64,
    workers: FuturesUnordered<JoinHandle<WorkerExit>>,
    direct_dials: HashMap<PublicKey, RunningDial>,
    room_dials: RoomDialScheduler,
}

impl<'a, H> Iteration<'a, H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(super) fn new(
        sessions: &'a Sessions<H>,
        directories: &'a CurrentDirectory,
        endpoint: Endpoint,
        scope: CancellationToken,
    ) -> Self {
        // The previous iteration closed its directory before its endpoint, so
        // this one starts from an empty directory. Only undelivered hang-ups carry over.
        let (directory, task) =
            DirectoryHandle::new(sessions.call_slot.clone(), Arc::clone(&sessions.audio));
        let directory_task = spawn_task(task.run());
        directories.install(&directory, endpoint.id());
        Self {
            sessions,
            directories,
            endpoint,
            scope,
            directory,
            directory_task: Some(directory_task),
            handshakes: Arc::new(Semaphore::new(MAX_INCOMING_HANDSHAKES)),
            rejected_initials: 0,
            workers: FuturesUnordered::new(),
            direct_dials: HashMap::new(),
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
                        WorkerExit::Direct(peer) => {
                            let finished = self.direct_dials.remove(&peer);
                            if let Some(next) = finished.and_then(|dial| dial.redial) {
                                self.dial(peer, Some(next)).await;
                            }
                        }
                        WorkerExit::Room(event) => self.room_dials.complete(event, Instant::now()),
                    }
                }
                (handshake, Some(incoming)) = next_incoming(&self.endpoint, &self.handshakes) => {
                    match incoming.accept() {
                        Ok(accepting) => {
                            info!(event = "incoming_connection", remote_addr = ?accepting.remote_addr());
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
                        Err(error) if unauthenticated_initial(&error) => {
                            self.rejected_initials += 1;
                            if self.rejected_initials == 1 {
                                info!(event = "incoming_packet_rejected", "Ignored an unauthenticated QUIC packet before opening a session");
                            }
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
            if let Some(running) = self.direct_dials.get_mut(&peer) {
                if let Some(id) = submitted
                    && running.attempt != id
                {
                    debug!(event = "dial_deferred_behind_retiring_worker", peer.id = %peer, attempt_id = id);
                    running.redial = Some(id);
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
            debug!(event = "dial_initial", peer.id = %peer);
            let id = match submitted {
                Some(id) => id,
                None => self.directory.begin_direct_attempt(peer).await,
            };
            self.direct_dials.insert(
                peer,
                RunningDial {
                    attempt: id,
                    redial: None,
                },
            );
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
                .open_session(peer, id, endpoint, scope, peer_scope, directory)
                .await;
            WorkerExit::Direct(peer)
        }));
    }

    async fn reconcile_room_dials(&mut self) {
        let desired = self.sessions.rooms.dial_targets(&self.endpoint.id()).await;
        // This runs every second, so it takes a directory turn only when a room needs the
        // result.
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
            .take_ready(Instant::now(), |peer| self.direct_dials.contains_key(peer))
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
        if self.rejected_initials > 1 {
            info!(
                event = "incoming_packets_rejected",
                count = self.rejected_initials
            );
        }
        self.scope.cancel();
        self.room_dials.cancel_all();
        self.sessions.rooms.revoke_admission();
        // One directory turn announces the stop and detaches every session. The directory
        // keeps serving cleanup until the workers that depend on it have joined.
        let events = states.clone();
        let sessions = self
            .directory
            .drain(move || events.emit(ManagerState::Stopped))
            .await;
        for session in sessions {
            session.teardown().await;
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

// noq reports a failed QUIC Initial check under the same code as other protocol
// errors. Keep warning on those, including if the library changes its reason.
fn unauthenticated_initial(error: &ConnectionError) -> bool {
    matches!(error, ConnectionError::TransportError(error)
        if error.code == TransportErrorCode::PROTOCOL_VIOLATION
            && error.reason == "authentication failed")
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

#[cfg(test)]
mod tests;
