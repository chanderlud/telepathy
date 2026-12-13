//! Handle-scoped manager startup, revision waits and endpoint supervision.
use super::{
    CoreState, JoinHandle, RuntimeIntent, RuntimeSnapshot, TelepathyCore,
    manager_states::ManagerStates,
    retry::manager_retry_delay_ms,
    room_dials::{RoomDialEvent, RoomDialScheduler},
    spawn_task,
};
use crate::internal::{
    Result, call::slot::CallSlotState, callbacks::CoreCallbacks, error::ErrorKind,
};
use crate::types::{Contact, ManagerState};
use iroh::{Endpoint, PublicKey};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::{
    Mutex,
    mpsc::{Receiver, Sender, UnboundedSender, channel, unbounded_channel},
};
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, interval, sleep_until, timeout};
use tokio_util::sync::CancellationToken;
use tracing::{Instrument, Span, debug, error, field, info, instrument, warn};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::{interval, sleep_until, timeout};

const ROOM_DIAL_RECONCILE_INTERVAL: Duration = Duration::from_secs(1);
const START_QUEUE_CAPACITY: usize = 8;

/// Upper bound on how long `try_start_session` will wait for the manager to
/// apply the runtime before returning `RuntimeNotReady`. Bounds the damage of
/// a stalled or panicked manager task that never calls `mark_runtime_applied`.
const START_SESSION_RUNTIME_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(crate) struct ManagerHandle {
    starts: Option<Sender<(PublicKey, u64)>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl ManagerHandle {
    #[instrument(name = "manager.spawn", skip_all)]
    pub(crate) fn start<C, H>(&mut self, core: &TelepathyCore<C, H>)
    where
        C: CoreCallbacks + Send + Sync + 'static,
        H: AudioHost + Send + Sync + Clone + 'static,
    {
        if self.starts.is_some() || core.core_state.runtime.stop_manager.is_cancelled() {
            return;
        }
        let (sender, receiver) = channel(START_QUEUE_CAPACITY);
        self.starts = Some(sender);
        *self.task.get_mut() = Some(spawn_task(
            core.clone().run_manager(receiver).in_current_span(),
        ));
    }

    pub(crate) async fn start_and_wait<C, H>(&mut self, core: &TelepathyCore<C, H>) -> Result<()>
    where
        C: CoreCallbacks + Send + Sync + 'static,
        H: AudioHost + Send + Sync + Clone + 'static,
    {
        self.start(core);
        let runtime = &core.core_state.runtime;
        runtime
            .wait_for_runtime_applied(runtime.desired_runtime()?.revision)
            .await
    }

    pub(crate) async fn join(&self) {
        // Keep the task registered even if this waiter is dropped mid-join.
        let mut task = self.task.lock().await;
        if let Some(handle) = task.as_mut() {
            if let Err(error) = handle.await {
                error!(event = "manager_join_failed", error = %error);
            }
            *task = None;
        }
    }

    pub(crate) async fn restart(&self, state: &CoreState) -> Result<()> {
        if state.call_slot.current() != CallSlotState::Idle {
            return Err(ErrorKind::ManagerRestartDuringCall.into());
        }
        let revision = state.runtime.restart_desired_runtime_infallible();
        state.runtime.wait_for_runtime_applied(revision).await
    }

    pub(crate) async fn start_session<C, H>(
        &self,
        core: &TelepathyCore<C, H>,
        contact: &Contact,
    ) -> Result<()>
    where
        C: CoreCallbacks + Send + Sync + 'static,
        H: AudioHost + Send + Sync + Clone + 'static,
    {
        let runtime = &core.core_state.runtime;
        let _gate = runtime.identity_session_gate.lock().await;
        runtime.add_desired_contact_infallible(contact.clone());
        self.await_runtime_applied(runtime, &CancellationToken::new())
            .await?;
        let sender = self.starts.as_ref().ok_or(ErrorKind::RuntimeNotReady)?;
        let attempt_id = core.begin_direct_attempt(contact.peer_id);
        if sender.send((contact.peer_id, attempt_id)).await.is_err() {
            core.complete_direct_attempt(contact.peer_id, attempt_id);
            return Err(ErrorKind::RuntimeNotReady.into());
        }
        Ok(())
    }

    pub(crate) async fn await_runtime_applied(
        &self,
        runtime: &RuntimeIntent,
        operation: &CancellationToken,
    ) -> Result<()> {
        if self.starts.is_none() {
            return Err(ErrorKind::RuntimeNotReady.into());
        }
        let revision = runtime.desired_runtime()?.revision;
        let wait = async {
            select! {
                biased;
                _ = operation.cancelled() => Ok(()),
                result = runtime.wait_for_runtime_applied(revision) => result,
            }
        };
        timeout(START_SESSION_RUNTIME_TIMEOUT, wait)
            .await
            .unwrap_or_else(|_| Err(ErrorKind::RuntimeNotReady.into()))
    }
}

enum ManagerIterationOutcome {
    Continue,
    Shutdown,
}

pub(super) enum ManagerDialEvent {
    Room(RoomDialEvent),
    DirectCompleted(PublicKey, u64),
}

impl<C, H> TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    async fn run_manager(self, mut receive_session: Receiver<(PublicKey, u64)>) {
        let manager_states = ManagerStates::spawn(Arc::clone(&self.callbacks));
        let mut retries = 0;
        loop {
            if self.core_state.runtime.stop_manager.is_cancelled() {
                break;
            }

            let last_launch = Instant::now();
            let runtime = match self.core_state.runtime.desired_runtime() {
                Ok(runtime) => runtime,
                Err(error) => {
                    error!(event = "desired_runtime_read_failed", error = %error);
                    break;
                }
            };
            let result = self
                .session_manager(&mut receive_session, runtime.clone(), &manager_states)
                .await;

            match result {
                Ok(ManagerIterationOutcome::Continue) => {
                    Span::current().record("restart_count", retries);
                    info!(event = "session_manager_exited");
                    retries = 0;
                }
                Ok(ManagerIterationOutcome::Shutdown) => break,
                Err(error) => {
                    if let Err(mark_error) = self
                        .core_state
                        .runtime
                        .mark_runtime_setup_failed(runtime.revision)
                    {
                        error!(
                            event = "runtime_setup_failure_mark_failed",
                            error = %mark_error
                        );
                    }
                    manager_states.emit(ManagerState::Failed);
                    Span::current().record("restart_count", retries);
                    error!(
                        event = "session_manager_failed",
                        retries,
                        error = %error
                    );
                    retries += 1;
                    let next_launch =
                        last_launch + Duration::from_millis(manager_retry_delay_ms(retries));
                    if next_launch > Instant::now() {
                        select! {
                            biased;
                            _ = self.core_state.runtime.stop_manager.cancelled() => break,
                            _ = runtime.cancellation.cancelled() => (),
                            _ = sleep_until(next_launch) => (),
                        }
                    }
                }
            }
        }
        // The manager's last state (normally the final `Stopped`) has been
        // handed to the frontend before the manager handle completes. This
        // does not wait for the frontend to answer it.
        manager_states.flush_invocations().await;
    }

    /// Builds the iroh endpoint, handles session start requests and incoming connections.
    #[instrument(
        name = "manager.run",
        skip_all,
        fields(manager.id = %Uuid::new_v4(), restart_count = field::Empty)
    )]
    async fn session_manager(
        &self,
        start: &mut Receiver<(PublicKey, u64)>,
        runtime: RuntimeSnapshot,
        manager_states: &ManagerStates,
    ) -> Result<ManagerIterationOutcome> {
        let setup_started = Instant::now();
        let iteration_cancellation = runtime.cancellation.clone();

        let Some(identity) = runtime.identity.as_ref() else {
            return Err(ErrorKind::NoIdentityAvailable.into());
        };
        let setup_result = self
            .core_state
            .runtime
            .setup_endpoint(identity, &iteration_cancellation, manager_states)
            .await;

        let endpoint = match setup_result {
            Ok(Some(endpoint)) => endpoint,
            Ok(None) => {
                manager_states.emit(ManagerState::Stopped);
                return if self.core_state.runtime.stop_manager.is_cancelled() {
                    Ok(ManagerIterationOutcome::Shutdown)
                } else {
                    Ok(ManagerIterationOutcome::Continue)
                };
            }
            Err(error) => return Err(error),
        };
        info!(
            event = "manager_endpoint_setup",
            elapsed_ms = setup_started.elapsed().as_millis() as u64
        );

        self.core_state
            .runtime
            .set_current_identity(identity.clone())
            .await;
        self.reset_sessions().await;
        self.core_state.audio.reset_peer_output_volumes()?;

        // handles to threads spawned by the session manager
        let mut handles: Vec<JoinHandle<()>> = Vec::new();
        // Cancelled when this iteration is superseded or starts its teardown. Every
        // dial and accept spawned below re-checks it under the session-map write
        // lock before publishing a session, so none can publish one after the
        // teardown's `reset_sessions()` drained the map.
        let iteration_scope = iteration_cancellation.child_token();
        let (dial_events, mut dial_event_receiver) = unbounded_channel();
        let mut direct_dials = HashSet::new();
        let mut room_dials = RoomDialScheduler::default();
        let mut room_reconcile_timer = interval(ROOM_DIAL_RECONCILE_INTERVAL);
        room_reconcile_timer.tick().await;
        // preload public identity
        let public_identity = self.core_state.runtime.peer_id().await;
        let mut pending_contacts: VecDeque<_> =
            runtime.contacts.iter().map(Contact::get_peer_id).collect();
        let mut published = false;

        let outcome = loop {
            if let Some(peer_id) = pending_contacts.pop_front() {
                if iteration_cancellation.is_cancelled() {
                    break ManagerIterationOutcome::Continue;
                }
                if peer_id != public_identity
                    && self.session_states.read().await.get(&peer_id).is_none()
                    && !room_dials.is_in_flight(peer_id)
                    && direct_dials.insert(peer_id)
                {
                    let attempt_id = self.begin_direct_attempt(peer_id);
                    let self_clone = self.clone();
                    let endpoint_clone = endpoint.clone();
                    let events = dial_events.clone();
                    let dial_scope = iteration_scope.clone();
                    handles.push(spawn_task(async move {
                        self_clone
                            .open_session(peer_id, endpoint_clone, dial_scope)
                            .await;
                        let _ = events.send(ManagerDialEvent::DirectCompleted(peer_id, attempt_id));
                    }));
                }
                continue;
            }

            if !published {
                if iteration_cancellation.is_cancelled()
                    || !self
                        .core_state
                        .runtime
                        .mark_runtime_applied(runtime.revision)?
                {
                    break ManagerIterationOutcome::Continue;
                }
                // Abandoned when the iteration is superseded or tears down
                // (`stop_manager` breaks the loop straight into the teardown, which
                // cancels `iteration_scope` before it emits `Stopped`).
                manager_states.emit_until(ManagerState::Active, iteration_scope.clone());
                if iteration_cancellation.is_cancelled()
                    || !self.core_state.runtime.is_runtime_applied()?
                {
                    break ManagerIterationOutcome::Continue;
                }
                published = true;
                continue;
            }

            select! {
                biased;
                _ = self.core_state.runtime.stop_manager.cancelled() => {
                    break ManagerIterationOutcome::Shutdown;
                },
                _ = iteration_cancellation.cancelled() => {
                    break ManagerIterationOutcome::Continue;
                },
                Some(incoming) = endpoint.accept() => {
                    info!(event = "incoming_connection", remote_addr = ?incoming.remote_addr());

                    let accepting = match incoming.accept() {
                        Ok(accepting) => accepting,
                        Err(error) => {
                            warn!(event = "accept_incoming_failed", error = %error);
                            continue;
                        }
                    };

                    // Complete the handshake off the manager loop: awaiting it inline
                    // stalls every queued incoming connection behind one slow or
                    // abandoned handshake until the QUIC idle timeout fires.
                    let self_clone = self.clone();
                    let accept_cancellation = iteration_scope.clone();
                    handles.push(spawn_task(
                        async move {
                            self_clone
                                .accept_incoming_session(accepting, accept_cancellation)
                                .await;
                        }
                        .in_current_span(),
                    ));
                }
                Some(event) = dial_event_receiver.recv() => {
                    match event {
                        ManagerDialEvent::Room(event) => room_dials.complete(event, Instant::now()),
                        ManagerDialEvent::DirectCompleted(peer, attempt_id) => {
                            direct_dials.remove(&peer);
                            self.complete_direct_attempt(peer, attempt_id);
                        }
                    }
                    self
                        .reconcile_room_dials(
                            &public_identity,
                            &endpoint,
                            &dial_events,
                            &direct_dials,
                            &mut room_dials,
                            &mut handles,
                            &iteration_scope,
                        )
                        .await;
                }
                _ = self.rooms.reconcile_requested() => {
                    self
                        .reconcile_room_dials(
                            &public_identity,
                            &endpoint,
                            &dial_events,
                            &direct_dials,
                            &mut room_dials,
                            &mut handles,
                            &iteration_scope,
                        )
                        .await;
                }
                _ = room_reconcile_timer.tick() => {
                    self
                        .reconcile_room_dials(
                            &public_identity,
                            &endpoint,
                            &dial_events,
                            &direct_dials,
                            &mut room_dials,
                            &mut handles,
                            &iteration_scope,
                        )
                        .await;
                }
                // start a new session
                Some((peer_id, attempt_id)) = start.recv() => {
                    if !self.is_current_direct_attempt(peer_id, attempt_id) {
                        debug!(event = "dial_ignored_stale_attempt", peer.id = %peer_id, attempt_id);
                        continue;
                    }
                    if peer_id == public_identity {
                        // prevents dialing yourself
                        debug!(event = "dial_ignored_self", peer.id = %peer_id);
                        self.complete_direct_attempt(peer_id, attempt_id);
                    } else if self.session_states.read().await.get(&peer_id).is_some() {
                        warn!(event = "ignored_redundant_outgoing", peer.id = %peer_id);
                        self.complete_direct_attempt(peer_id, attempt_id);
                    } else if room_dials.is_in_flight(peer_id) {
                        debug!(event = "dial_coalesced_room_in_flight", peer.id = %peer_id);
                        self.complete_direct_attempt(peer_id, attempt_id);
                    } else if !direct_dials.insert(peer_id) {
                        debug!(event = "dial_coalesced_in_flight", peer.id = %peer_id);
                    } else {
                        debug!(event = "dial_initial", peer.id = %peer_id);
                        let self_clone = self.clone();
                        let endpoint_clone = endpoint.clone();
                        let events = dial_events.clone();
                        let dial_scope = iteration_scope.clone();
                        handles.push(spawn_task(async move {
                            self_clone
                                .open_session(peer_id, endpoint_clone, dial_scope)
                                .await;
                            let _ = events.send(ManagerDialEvent::DirectCompleted(peer_id, attempt_id));
                        }));
                    }
                }
                else => {
                    warn!(event = "edge_case", case = "session_manager_else_branch");
                    break ManagerIterationOutcome::Continue;
                },
            }
        };

        debug!(event = "manager_teardown_start");
        iteration_scope.cancel();
        room_dials.cancel_all();
        self.rooms.revoke_admission();
        manager_states.emit(ManagerState::Stopped);
        self.cancel_outbound_connections.notify_waiters();
        self.outbound_attempts.write().await.clear();
        self.reset_sessions().await;
        self.rooms.reset_active().await;
        // join all sessions created in manager; a task that panicked must not skip
        // the remaining joins or the endpoint close below
        let mut join_error = None;
        for handle in handles {
            if let Err(error) = handle.await {
                error!(event = "manager_task_join_failed", error = %error);
                join_error.get_or_insert(error);
            }
        }
        debug!(event = "manager_session_handles_joined");
        // TODO this currently takes 3 seconds when there are outgoing connections, i think we need to decouple the UI disappearing from the shutdown
        endpoint.close().await;
        debug!(event = "endpoint_closed");
        if let Some(error) = join_error {
            return Err(error.into());
        }
        Ok(outcome)
    }

    #[allow(clippy::too_many_arguments)]
    async fn reconcile_room_dials(
        &self,
        local_peer: &PublicKey,
        endpoint: &Endpoint,
        events: &UnboundedSender<ManagerDialEvent>,
        direct_dials: &HashSet<PublicKey>,
        room_dials: &mut RoomDialScheduler,
        handles: &mut Vec<JoinHandle<()>>,
        iteration_scope: &CancellationToken,
    ) {
        let desired = self.rooms.dial_targets(local_peer).await;
        // Without a live room there is nothing to dial or rearm: drop any room
        // dials and return before touching the session map. This runs on the
        // manager loop every second, so reading the map here would stop the loop
        // from accepting incoming connections whenever a session-map writer is
        // active, even though no room needs the result.
        if desired.is_none() {
            room_dials.cancel_all();
            return;
        }
        let sessions: Vec<_> = self
            .session_states
            .read()
            .await
            .iter()
            .map(|(peer, state)| (*peer, Arc::clone(state)))
            .collect();
        let active_sessions: HashSet<_> = sessions.iter().map(|(peer, _)| *peer).collect();
        let admitted_sessions = if let Some((room_generation, peers)) = &desired {
            let admitted: HashSet<_> = sessions
                .iter()
                .filter_map(|(peer, state)| {
                    (peers.contains(peer) && state.is_admitted_to_room(*room_generation))
                        .then_some(*peer)
                })
                .collect();
            for (peer, state) in &sessions {
                if peers.contains(peer)
                    && !admitted.contains(peer)
                    && room_dials.rearm(*peer, *room_generation, Instant::now())
                {
                    state.notify_room_reconcile(*room_generation);
                }
            }
            admitted
        } else {
            HashSet::new()
        };
        room_dials.reconcile(
            desired,
            &admitted_sessions,
            &active_sessions,
            Instant::now(),
        );

        for launch in room_dials.take_ready(Instant::now(), direct_dials) {
            let outbound_generation = self.begin_outbound_attempt(launch.peer).await;
            let self_clone = self.clone();
            let endpoint_clone = endpoint.clone();
            let events = events.clone();
            let dial_scope = iteration_scope.clone();
            handles.push(spawn_task(async move {
                self_clone
                    .open_room_session(
                        launch,
                        outbound_generation,
                        endpoint_clone,
                        events,
                        dial_scope,
                    )
                    .await;
            }));
        }
    }
}
