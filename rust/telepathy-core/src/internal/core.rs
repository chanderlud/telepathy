//! `TelepathyCore` lifecycle: session manager spawns per-peer sessions, each session
//! negotiates incoming or outgoing calls, then transitions into direct [`call_handshake`]
//! or room [`room_handshake`] handling.

pub(crate) mod manager_states;
mod video_call;
use manager_states::ManagerStates;
use video_call::CallVideo;

use crate::internal::callbacks::CoreCallbacks;
use crate::internal::connections::{
    ConstConnection, DynamicConnection, SharedConnections, audio_input, audio_output,
};
use crate::internal::error::{
    AudioStreamError, CALL_END_ALREADY_ACTIVE, CALL_END_GENERIC, CallEndMessage, Error, ErrorKind,
    peer_busy_message, peer_goodbye_reason_message, peer_no_response_message,
    peer_not_accepted_message, peer_unexpected_message,
};
use crate::internal::helpers::OutputHelper;
use crate::internal::helpers::{RoomTaskOutcome, join_room_task_bounded};
use crate::internal::messages::{
    AudioHeader, GoodbyeReason, ProtocolMessage, RoomControl, RoomJoinAdmission, RoomMessage,
};
use crate::internal::security::{
    POST_QUANTUM_REQUIRED, POST_QUANTUM_REQUIRED_REASON, ended_session_status, session_security,
};
use crate::internal::state::{
    CallSlot, CallSlotAcquireResult, CallSlotSnapshot, CallSlotState, CoreState, RuntimeSnapshot,
    StatisticsCollectorState, room_hash_for_peers,
};
use crate::internal::utils::{JoinHandle, spawn_task};
#[cfg(target_os = "ios")]
use crate::internal::utils::{configure_audio_session, deactivate_audio_session};
use crate::internal::utils::{loopback, read_message, statistics_collector, write_message};
use crate::internal::{
    ALPN, EarlyCallState, HELLO_TIMEOUT, KEEP_ALIVE, MAX_RINGTONE_LENGTH, Result, RoomState,
    SESSION_MAX_FRAME_LENGTH, SessionState,
};
use crate::overlay::CONNECTED;
use crate::overlay::Overlay;
use crate::types::{
    CallState, ChatMessage, CodecConfig, Contact, ManagerState, NetworkConfig, ScreenshareConfig,
    SessionRefusal, SessionStatus, VideoTerminalReason,
};
use chrono::Local;
use iroh::endpoint::{
    Accepting, ConnectError, ConnectingError, Connection, ConnectionError, RecvStream, SendStream,
    VarInt,
};
use iroh::{Endpoint, PublicKey};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
#[cfg(target_family = "wasm")]
use telepathy_audio::WebAudioWrapper;
use telepathy_audio::devices::AudioHost;
use tokio::select;
#[cfg(target_family = "wasm")]
use tokio::sync::Mutex;
use tokio::sync::mpsc::{
    Receiver, Sender, UnboundedReceiver, UnboundedSender, channel, unbounded_channel,
};
use tokio::sync::{Notify, RwLock, oneshot};
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, Interval, interval, sleep, sleep_until, timeout};
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
use tokio_util::sync::CancellationToken;
use tracing::{Instrument, Span, debug, error, field, info, instrument, warn};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::{Interval, interval, sleep, sleep_until, timeout};

const MANAGER_RETRY_BASE_MS: u64 = 500;
const MANAGER_RETRY_MAX_MS: u64 = 30_000;
const ROOM_DIAL_CONCURRENCY: usize = 4;
const ROOM_DIAL_RECONCILE_INTERVAL: Duration = Duration::from_secs(1);
const ROOM_DIAL_BACKOFF_BASE_MS: u64 = 100;
const ROOM_DIAL_BACKOFF_MAX_MS: u64 = 30_000;
/// failed attempts before a room dial is exhausted; the backoff curve reaches
/// the 30s cap at retry 10, so exhaustion follows ~80s of active retrying
const ROOM_DIAL_MAX_RETRIES: u32 = 10;
const ROOM_DIAL_EXISTING_SESSION_BACKOFF: Duration = Duration::from_secs(5);

pub struct TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// The audio host
    pub(crate) host: H,

    /// Core state for telepathy
    pub core_state: CoreState,

    /// Tracks state for the current room
    pub(crate) room_state: Arc<RwLock<Option<RoomState>>>,

    room_reconcile: Arc<Notify>,

    pending_room_admission: PendingRoomAdmissionRegistry,

    pending_session_candidates: PendingSessionCandidateRegistry,

    /// Accept prompts parked when an outbound collision winner replaced the session
    /// mid-prompt; the replacement session's re-driven negotiation adopts the handle
    /// so the user's prompt survives the swap instead of being cancelled.
    pending_accept_transfers: PendingAcceptTransferRegistry,

    /// The user's answer to an incoming offer, kept so that when a dial collision
    /// replaces the answering session, the replacement answers the caller's re-driven
    /// offer instead of prompting again.
    accepted_answers: AcceptedAnswerRegistry,

    /// Our outbound direct dials that are still connecting, per peer.
    in_flight_dials: InFlightDials,

    /// The offer id of our pending outgoing direct call, reused when the call is
    /// re-driven on a collision replacement.
    outgoing_offers: OutgoingOffers,

    /// Outgoing offers the user hung up on, kept so a replacement session can tell the
    /// peer when the hang-up had no live stream to travel on.
    withdrawn_offers: WithdrawnOffers,

    /// Keeps track of and controls the sessions
    pub session_states: Arc<RwLock<HashMap<PublicKey, Arc<SessionState>>>>,

    /// Signals the session manager to start a new session
    pub start_session: Option<Sender<(PublicKey, u64)>>,

    pub(crate) cancel_outbound_connections: Arc<Notify>,

    /// Monotonic outbound dial generation per peer; stale attempts must not emit UI status.
    pub(crate) outbound_attempts: Arc<RwLock<HashMap<PublicKey, u64>>>,

    session_availability: Arc<SessionAvailability>,

    /// A reference to the object that controls the call overlay
    pub(crate) overlay: Overlay,

    /// A wrapper to provide audio input on the web
    #[cfg(target_family = "wasm")]
    pub(crate) web_input: Arc<Mutex<Option<WebAudioWrapper>>>,

    /// callback methods provided by the flutter frontend
    pub(crate) callbacks: Arc<C>,
}

impl<C, H> TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(crate) fn install_pending_room_admission(
        &self,
        owner: CallSlotSnapshot,
        members: &[PublicKey],
        join_cancel: CancellationToken,
    ) -> PendingRoomAdmissionLease {
        self.pending_room_admission
            .install(owner, members, join_cancel)
    }

    /// Cancels the unpublished room join that owns `owner`, if there is one.
    ///
    /// Returns `false` when no pending join holds that exact slot snapshot (the room
    /// has already published its `RoomState`, or the slot belongs to something else).
    pub(crate) fn cancel_pending_room_join(&self, owner: CallSlotSnapshot) -> bool {
        self.pending_room_admission.cancel_join_if_match(owner)
    }

    /// Cancels whatever room join is still between slot acquisition and publication.
    pub(crate) fn cancel_any_pending_room_join(&self) {
        self.pending_room_admission.cancel_join();
    }

    pub(crate) fn request_room_reconcile(&self) {
        self.room_reconcile.notify_one();
    }

    async fn is_admitted_room_peer(&self, peer: &PublicKey) -> Result<bool> {
        let owner = self.core_state.call_slot.snapshot()?;
        if self.pending_room_admission.allows(peer, owner) {
            return Ok(true);
        }
        Ok(self.is_in_room(peer).await)
    }

    fn pending_room_negotiation_for_peer(
        &self,
        peer: &PublicKey,
    ) -> Result<Option<PendingRoomNegotiationSnapshot>> {
        let owner = self.core_state.call_slot.snapshot()?;
        Ok(self.pending_room_admission.negotiation_for(peer, owner))
    }

    async fn active_room_handshake_for_peer(
        &self,
        peer: &PublicKey,
        expected_room_hash: u64,
    ) -> Option<(Sender<RoomMessage>, CancellationToken)> {
        self.room_handshake_snapshot_for_peer(peer, expected_room_hash)
            .await
    }

    async fn active_room_generation_for_peer(
        &self,
        peer: &PublicKey,
        expected_room_hash: u64,
    ) -> Option<u64> {
        self.room_state
            .read()
            .await
            .as_ref()
            .filter(|state| {
                !state.cancel.is_cancelled()
                    && state.peers.contains(peer)
                    && state.room_hash() == expected_room_hash
            })
            .map(|state| state.generation)
    }

    async fn is_current_room_dial(&self, peer: &PublicKey, room_generation: u64) -> bool {
        self.room_state.read().await.as_ref().is_some_and(|state| {
            !state.cancel.is_cancelled()
                && state.generation == room_generation
                && state.peers.contains(peer)
        })
    }

    async fn await_room_state_for_peer(
        &self,
        stop_session: &CancellationToken,
        peer: &PublicKey,
        expected_room_hash: u64,
    ) -> Result<Option<(Sender<RoomMessage>, CancellationToken)>> {
        loop {
            if let Some(active) = self
                .active_room_handshake_for_peer(peer, expected_room_hash)
                .await
            {
                return Ok(Some(active));
            }
            if stop_session.is_cancelled() {
                return Ok(None);
            }

            let Some(pending) = self.pending_room_negotiation_for_peer(peer)? else {
                return Ok(self
                    .active_room_handshake_for_peer(peer, expected_room_hash)
                    .await);
            };
            if pending.expected_room_hash != expected_room_hash {
                return Ok(None);
            }
            select! {
                biased;
                _ = stop_session.cancelled() => return Ok(None),
                _ = pending.completion.cancelled() => {}
            }
        }
    }

    pub fn new(
        host: H,
        network_config: &NetworkConfig,
        screenshare_config: &ScreenshareConfig,
        overlay: &Overlay,
        codec_config: &CodecConfig,
        callbacks: C,
    ) -> TelepathyCore<C, H> {
        Self {
            host,
            core_state: CoreState::new(network_config, screenshare_config, codec_config),
            room_state: Default::default(),
            room_reconcile: Default::default(),
            pending_room_admission: Default::default(),
            pending_session_candidates: Default::default(),
            pending_accept_transfers: Default::default(),
            accepted_answers: Default::default(),
            in_flight_dials: Default::default(),
            outgoing_offers: Default::default(),
            withdrawn_offers: Default::default(),
            session_states: Default::default(),
            start_session: None,
            cancel_outbound_connections: Default::default(),
            outbound_attempts: Default::default(),
            session_availability: Default::default(),
            overlay: overlay.clone(),
            #[cfg(target_family = "wasm")]
            web_input: Default::default(),
            callbacks: Arc::new(callbacks),
        }
    }

    /// Spawns the manager & returns the handle if no manager exists yet
    #[instrument(name = "manager.spawn", skip_all)]
    pub async fn start_manager(&mut self) -> Option<JoinHandle<()>> {
        // only allow one manager
        if self.start_session.is_some() {
            return None;
        }

        let (start_session, mut receive_session) = channel(8);

        self.start_session = Some(start_session);
        let manager_states = ManagerStates::spawn(Arc::clone(&self.callbacks));

        // start the session manager
        let manager_clone = self.clone();
        Some(spawn_task(
            async move {
                let mut retries = 0;
                loop {
                    if manager_clone.core_state.stop_manager.is_cancelled() {
                        break;
                    }

                    let last_launch = Instant::now();
                    let runtime = match manager_clone.core_state.desired_runtime() {
                        Ok(runtime) => runtime,
                        Err(error) => {
                            error!(event = "desired_runtime_read_failed", error = %error);
                            break;
                        }
                    };
                    let result = manager_clone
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
                            if let Err(mark_error) = manager_clone
                                .core_state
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
                            let next_launch = last_launch
                                + Duration::from_millis(manager_retry_delay_ms(retries));
                            if next_launch > Instant::now() {
                                select! {
                                    biased;
                                    _ = manager_clone.core_state.stop_manager.cancelled() => break,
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
            .in_current_span(),
        ))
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
            .setup_endpoint(identity, &iteration_cancellation, manager_states)
            .await;

        let endpoint = match setup_result {
            Ok(Some(endpoint)) => endpoint,
            Ok(None) => {
                manager_states.emit(ManagerState::Stopped);
                return if self.core_state.stop_manager.is_cancelled() {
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

        *self.core_state.identity.write().await = runtime.identity.clone();
        self.reset_sessions().await;
        self.core_state.reset_peer_output_volumes()?;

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
        let public_identity = self.peer_id().await;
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
                    || !self.core_state.mark_runtime_applied(runtime.revision)?
                {
                    break ManagerIterationOutcome::Continue;
                }
                // Abandoned when the iteration is superseded or tears down
                // (`stop_manager` breaks the loop straight into the teardown, which
                // cancels `iteration_scope` before it emits `Stopped`).
                manager_states.emit_until(ManagerState::Active, iteration_scope.clone());
                if iteration_cancellation.is_cancelled() || !self.core_state.is_runtime_applied()? {
                    break ManagerIterationOutcome::Continue;
                }
                self.core_state.manager_active.notify_waiters();
                published = true;
                continue;
            }

            select! {
                biased;
                _ = self.core_state.stop_manager.cancelled() => {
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
                _ = self.room_reconcile.notified() => {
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
        self.pending_room_admission.cancel_current();
        manager_states.emit(ManagerState::Stopped);
        self.cancel_outbound_connections.notify_waiters();
        self.outbound_attempts.write().await.clear();
        self.reset_sessions().await;
        // reset room state
        if let Some(state) = self.room_state.write().await.take() {
            state.end_call.notify_one();
            state.cancel.cancel();
        }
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
        let desired = self.room_state.read().await.as_ref().and_then(|state| {
            (!state.cancel.is_cancelled()).then(|| {
                (
                    state.generation,
                    state
                        .peers
                        .iter()
                        .copied()
                        .filter(|peer| peer != local_peer && local_peer < peer)
                        .collect::<HashSet<_>>(),
                )
            })
        });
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

    /// Completes one incoming handshake and starts its session. `iteration_cancellation`
    /// is the manager iteration's scope; `initialize_session` re-checks it before
    /// publishing, because the contact lookup below can outlast the iteration.
    async fn accept_incoming_session(
        &self,
        accepting: Accepting,
        iteration_cancellation: CancellationToken,
    ) {
        let connection = select! {
            biased;
            _ = self.core_state.stop_manager.cancelled() => return,
            _ = iteration_cancellation.cancelled() => return,
            result = accepting => match result {
                Ok(connection) => connection,
                Err(error) => {
                    warn!(event = "incoming_connection_failed", error = %error);
                    return;
                }
            },
        };

        let peer_id = connection.remote_id();
        let contact = self.callbacks.get_contact(peer_id.to_vec()).await;
        if contact.is_none() {
            match self.is_admitted_room_peer(&peer_id).await {
                Ok(true) => {}
                Ok(false) => {
                    warn!(event = "unknown_peer_connected", peer.id = %peer_id);
                    connection.close(VarInt::from_u32(1), b"unknown peer");
                    return;
                }
                Err(error) => {
                    error!(event = "incoming_admission_check_failed", peer.id = %peer_id, error = %error);
                    connection.close(VarInt::from_u32(1), b"admission check failed");
                    return;
                }
            }
        }

        let candidate_attempt = self.handoff_incoming_candidate(peer_id);
        if let Err(error) = self
            .initialize_session(
                peer_id,
                connection,
                None,
                candidate_attempt,
                None,
                &iteration_cancellation,
            )
            .await
        {
            error!(event = "session_init_failed", error = %error);
        }
    }

    async fn open_room_session(
        &self,
        launch: RoomDialLaunch,
        outbound_generation: u64,
        endpoint: Endpoint,
        events: UnboundedSender<ManagerDialEvent>,
        iteration_scope: CancellationToken,
    ) {
        let peer = launch.peer;
        self.emit_outbound_status(peer, outbound_generation, SessionStatus::Connecting)
            .await;

        select! {
            _ = launch.cancel.cancelled() => {
                debug!(event = "room_outbound_connection_canceled", peer.id = %peer);
            }
            _ = self.cancel_outbound_connections.notified() => {
                debug!(event = "room_outbound_connection_manager_canceled", peer.id = %peer);
            }
            result = endpoint.connect(peer, ALPN) => {
                match result {
                    Ok(connection) => {
                        info!(event = "room_connect_succeeded", peer.id = %peer);
                        if launch.cancel.is_cancelled()
                            || !self.is_current_room_dial(&peer, launch.room_generation).await
                        {
                            connection.close(VarInt::from_u32(0), b"room dial canceled");
                        } else if let Err(error) = self
                            .initialize_session(
                                peer,
                                connection,
                                Some(outbound_generation),
                                None,
                                None,
                                &iteration_scope,
                            )
                            .await
                        {
                            error!(event = "room_session_init_failed", error = %error);
                        }
                    }
                    Err(error) => {
                        warn!(event = "room_connect_failed", peer.id = %peer, error = %error);
                        self.emit_outbound_status(peer, outbound_generation, SessionStatus::Inactive)
                            .await;
                    }
                }
            }
        }

        let _ = events.send(ManagerDialEvent::Room(RoomDialEvent {
            peer,
            room_generation: launch.room_generation,
            attempt_id: launch.attempt_id,
        }));
    }

    /// Called by the dialer to open a connection and initialize a session
    #[instrument(
        name = "session.open",
        skip_all,
        fields(peer.id = %peer)
    )]
    async fn open_session(
        &self,
        peer: PublicKey,
        endpoint: Endpoint,
        iteration_scope: CancellationToken,
    ) {
        // Held until the dial fails or its session has resolved any collision.
        let in_flight = self.in_flight_dials.begin(peer);
        let generation = self.begin_outbound_attempt(peer).await;
        self.emit_outbound_status(peer, generation, SessionStatus::Connecting)
            .await;

        let connect_future = async {
            let mut retries = 0;
            loop {
                match endpoint.connect(peer, ALPN).await {
                    Ok(connection) => {
                        break Some(connection);
                    }
                    Err(error) => {
                        if let ConnectError::Connecting {
                            source:
                                ConnectingError::ConnectionError {
                                    source: ConnectionError::TimedOut,
                                    ..
                                },
                            ..
                        } = error
                        {
                            break None;
                        }

                        if retries > 3 {
                            break None;
                        } else {
                            retries += 1;
                            warn!(event = "connect_failed", peer.id = %peer, error = %error, retries = retries);
                        }
                    }
                }
            }
        };

        select! {
            biased;
            // A token, unlike `notify_waiters()`, is still observed by a dial that
            // was inside its Connecting callback when the teardown started.
            _ = iteration_scope.cancelled() => {
                warn!(event = "outbound_connection_canceled", peer = %peer);
            }
            result = connect_future => {
                if let Some(connection) = result {
                    info!(event = "connect_succeeded", peer.id = %peer);
                    if let Err(error) = self
                        .initialize_session(
                            peer,
                            connection,
                            Some(generation),
                            None,
                            Some(in_flight),
                            &iteration_scope,
                        )
                        .await
                    {
                        error!(event = "session_init_failed", error = %error);
                    }
                } else {
                    warn!(event = "connect_abandoned", peer.id = %peer);
                    self.emit_outbound_status(
                        peer,
                        generation,
                        SessionStatus::Inactive,
                    )
                    .await;
                }
            }
        }
    }

    /// Entry point to a session that sets up state and spawns session outer
    #[instrument(name = "session.init", skip_all, fields(peer.id = %peer, session.id = field::Empty))]
    async fn initialize_session(
        &self,
        peer: PublicKey,
        connection: Connection,
        outbound_generation: Option<u64>,
        incoming_candidate: Option<IncomingCandidateLease>,
        mut dial_landing: Option<InFlightDial>,
        iteration_scope: &CancellationToken,
    ) -> Result<()> {
        let session_generation = match outbound_generation {
            Some(generation) => generation,
            None => self.get_outbound_generation(peer).await,
        };

        let contact_option = self.callbacks.get_contact(peer.to_vec()).await;
        let contact = contact_option.unwrap_or_else(|| {
            // there may be no contact for members of a group
            debug!(event = "group_contact_created", peer.id = %peer);
            Contact {
                id: Uuid::new_v4().to_string(),
                nickname: String::from("GroupContact"),
                peer_id: peer,
                output_volume: 0_f32,
                is_room_only: true,
            }
        });

        let security = session_security(&connection);
        if self.core_state.require_post_quantum.load(Relaxed) && !security.post_quantum {
            warn!(
                event = "session_refused_not_post_quantum",
                peer.id = %peer,
                key_exchange = %security.key_exchange
            );
            connection.close(
                VarInt::from_u32(POST_QUANTUM_REQUIRED),
                POST_QUANTUM_REQUIRED_REASON,
            );
            drop(incoming_candidate);
            drop(dial_landing);
            if !contact.is_room_only {
                let refusal = SessionRefusal::NotPostQuantum {
                    key_exchange: security.key_exchange,
                };
                self.emit_session_closed(
                    peer,
                    session_generation,
                    SessionStatus::Refused { refusal },
                )
                .await;
            }
            return Ok(());
        }
        info!(
            event = "session_security",
            peer.id = %peer,
            key_exchange = %security.key_exchange,
            post_quantum = security.post_quantum
        );

        self.core_state.set_peer_output_volume(&contact)?;

        // sends messages to the session from elsewhere in the program
        let message_channel = channel::<ProtocolMessage>(8);
        // create the state and a clone of it for the session
        let state = Arc::new(SessionState::new(
            &message_channel.0,
            self.session_video(peer),
        ));
        Span::current().record("session.id", state.id.to_string());
        let local_peer = self.peer_id().await;
        let is_room = self.is_in_room(&peer).await;
        let keep_new_session =
            should_keep_new_session(&local_peer, &peer, connection.side().is_client());
        let mut states = self.session_states.write().await;
        // Checked under the same write lock `reset_sessions()` drains with: the
        // session either lands before the drain and is torn down with the rest, or
        // sees the cancelled iteration here and is never published.
        if iteration_scope.is_cancelled() || self.core_state.stop_manager.is_cancelled() {
            drop(states);
            info!(event = "session_init_manager_stopped", peer.id = %peer);
            connection.close(VarInt::from_u32(0), b"manager stopped");
            return Ok(());
        }
        let mut deferred_candidate = None;
        let mut retained_transport = None;
        let old_state_option = if let Some(old_state) = states.get(&peer).cloned() {
            if keep_new_session {
                states.insert(peer, state.clone());
                self.publish_session_locked(peer);
            } else {
                deferred_candidate = self
                    .pending_session_candidates
                    .try_install(peer, old_state.id);
            }

            Some(old_state)
        } else {
            states.insert(peer, state.clone());
            self.publish_session_locked(peer);
            None
        };
        drop(states);

        if let Some(old_state) = old_state_option {
            if keep_new_session {
                warn!(
                    event = "session_collision_kept_new",
                    peer.id = %peer,
                    peer.local = %local_peer,
                    session.id = %state.id,
                    old_session.id = %old_state.id,
                    connection.side.client = connection.side().is_client()
                );
                if is_room {
                    state.defer_room_predecessor(old_state).await;
                } else {
                    // our own dial won the glare against a live session: a pending
                    // accept prompt on the loser parks for adoption rather than
                    // being cancelled
                    if connection.side().is_client() {
                        old_state.mark_replaced_by_outbound();
                    }
                    old_state.teardown().await;
                }
                // the dial has landed and replaced its predecessor
                drop(dial_landing.take());
            } else if let Some(candidate) = deferred_candidate {
                drop(dial_landing.take());
                drop(incoming_candidate);
                warn!(
                    event = "session_collision_deferred_candidate",
                    peer.id = %peer,
                    peer.local = %local_peer,
                    session.id = %state.id,
                    old_session.id = %old_state.id,
                    connection.side.client = connection.side().is_client()
                );

                let is_client = connection.side().is_client();
                let stream_result = if is_client {
                    Span::current().record("session.role", "dialer");
                    select! {
                        _ = candidate.cancelled() => {
                            connection.close(VarInt::from_u32(0), b"session candidate canceled");
                            return Ok(());
                        }
                        _ = connection.closed() => return Ok(()),
                        result = connection.open_bi() => result,
                    }
                } else {
                    Span::current().record("session.role", "listener");
                    select! {
                        _ = candidate.cancelled() => {
                            connection.close(VarInt::from_u32(0), b"session candidate canceled");
                            return Ok(());
                        }
                        _ = connection.closed() => return Ok(()),
                        result = connection.accept_bi() => result,
                    }
                };
                let mut transport = match stream_result {
                    Ok(streams) => SessionTransport::new(streams),
                    Err(error) => {
                        error!(event = "session_candidate_stream_failure", error = ?error, peer.id = %peer);
                        return Ok(());
                    }
                };
                if is_client {
                    select! {
                        _ = candidate.cancelled() => {
                            connection.close(VarInt::from_u32(0), b"session candidate canceled");
                            return Ok(());
                        }
                        _ = connection.closed() => return Ok(()),
                        result = write_message(&mut transport.send, &ProtocolMessage::KeepAlive) => {
                            if let Err(error) = result {
                                warn!(event = "session_candidate_bootstrap_write_failure", error = ?error, peer.id = %peer);
                                return Ok(());
                            }
                        }
                    }
                }

                loop {
                    let slot_before_read = self.core_state.call_slot.snapshot()?;
                    select! {
                        _ = candidate.cancelled() => {
                            connection.close(VarInt::from_u32(0), b"session candidate canceled");
                            return Ok(());
                        }
                        _ = connection.closed() => return Ok(()),
                        _ = old_state.finished() => break,
                        result = read_message(&mut transport.recv) => {
                            let message = match result {
                                Ok(message) => message,
                                Err(error) => {
                                    warn!(event = "session_candidate_stream_read_failure", error = ?error, peer.id = %peer);
                                    return Ok(());
                                }
                            };
                            let can_reply_busy = if matches!(
                                &message,
                                ProtocolMessage::Hello {
                                    ringtone,
                                    audio_header,
                                    room_hash: None,
                                    ..
                                } if audio_header.is_valid() && ringtone_is_within_limit(ringtone)
                            ) {
                                let slot_after_read = self.core_state.call_slot.snapshot()?;
                                let predecessor_current = {
                                    let states = self.session_states.read().await;
                                    states.get(&peer).is_some_and(|current| current.id == old_state.id)
                                };
                                !candidate.is_cancelled()
                                    && !old_state.is_finished()
                                    && predecessor_current
                                    && slot_before_read == slot_after_read
                                    && slot_after_read.state == CallSlotState::ActiveDirect
                                    && slot_after_read.direct_peer == Some(peer)
                            } else {
                                false
                            };

                            match &message {
                                ProtocolMessage::KeepAlive => {
                                    info!(event = "session_candidate_keepalive_received", peer.id = %peer);
                                    continue;
                                }
                                ProtocolMessage::Busy => continue,
                                _ if can_reply_busy => {
                                    if let Err(error) = write_message(&mut transport.send, &ProtocolMessage::Busy).await {
                                        warn!(event = "session_candidate_busy_write_failure", error = ?error, peer.id = %peer);
                                        return Ok(());
                                    }
                                }
                                _ => {
                                    transport.buffered_message = Some(message);
                                    info!(
                                        event = "session_candidate_message_buffered",
                                        peer.id = %peer,
                                        session.id = %state.id,
                                        old_session.id = %old_state.id
                                    );
                                    break;
                                }
                            }
                        }
                    }
                }

                select! {
                    _ = candidate.cancelled() => {
                        connection.close(VarInt::from_u32(0), b"session candidate canceled");
                        return Ok(());
                    }
                    _ = connection.closed() => return Ok(()),
                    _ = old_state.finished() => {}
                }

                let mut states = self.session_states.write().await;
                if candidate.is_cancelled()
                    || states
                        .get(&peer)
                        .is_none_or(|current| current.id != old_state.id)
                {
                    drop(states);
                    connection.close(VarInt::from_u32(0), b"session predecessor replaced");
                    return Ok(());
                }
                states.insert(peer, state.clone());
                self.publish_session_locked(peer);
                candidate.promote();
                drop(states);
                retained_transport = Some(transport);
                info!(
                    event = "session_collision_candidate_promoted",
                    peer.id = %peer,
                    session.id = %state.id,
                    old_session.id = %old_state.id
                );
            } else {
                drop(dial_landing.take());
                drop(incoming_candidate);
                warn!(
                    event = "session_collision_kept_existing",
                    peer.id = %peer,
                    peer.local = %local_peer,
                    session.id = %state.id,
                    old_session.id = %old_state.id,
                    connection.side.client = connection.side().is_client()
                );
                state.teardown().await;
                connection.close(VarInt::from_u32(0), &[]);
                return Ok(());
            }
        } else {
            drop(incoming_candidate);
        }
        drop(dial_landing);

        self.request_room_reconcile();

        // connection monitor sends SessionStatus::Connected to the frontend
        let state_clone = state.clone();
        let callbacks_clone = self.callbacks.clone();
        let connection_clone = connection.clone();
        let monitor_security = security.clone();
        let require_post_quantum = self.core_state.require_post_quantum.clone();
        spawn_task(async move {
            state_clone
                .connection_monitor(
                    connection_clone,
                    callbacks_clone,
                    peer,
                    monitor_security,
                    require_post_quantum,
                )
                .await;
        });

        let _ = self
            .session_outer(
                peer,
                &connection,
                &state,
                &contact,
                message_channel,
                retained_transport,
            )
            .await;
        // Read before any local close below: closing locally replaces the peer's close reason.
        let ended_status = ended_session_status(
            &connection,
            &security,
            self.core_state.require_post_quantum.load(Relaxed),
        );
        state.mark_finished();

        let restored_room_predecessor =
            if let Some(predecessor) = state.take_deferred_room_predecessor().await {
                let mut states = self.session_states.write().await;
                if predecessor.can_restore_room_predecessor()
                    && states
                        .get(&peer)
                        .is_some_and(|current| current.id == state.id)
                {
                    states.insert(peer, predecessor);
                    true
                } else {
                    drop(states);
                    predecessor.teardown().await;
                    false
                }
            } else {
                false
            };
        if restored_room_predecessor {
            connection.close(VarInt::from_u32(0), b"replacement aborted");
        }

        // Determine whether this session is still the current map entry for `peer`. If a newer
        // session has already replaced us (collision-loser cleanup, reset_sessions drain, or
        // test-driven map removal that produces a "stale" session), the connection is owned by
        // the active replacement session, so we MUST NOT close it. We also MUST NOT touch
        // call-slot state, output volume, or emit Inactive — all of those are owned by the
        // replacement session.
        let mut states = self.session_states.write().await;
        let mut candidate_resolution = states
            .get(&peer)
            .is_some_and(|current| current.id == state.id)
            .then(|| {
                self.pending_session_candidates
                    .resolution_for(peer, state.id)
            })
            .flatten();
        let mut candidate_aborted_with_terminal = false;
        if candidate_resolution.is_some() {
            info!(
                event = "session_candidate_resolution_wait",
                peer.id = %peer,
                session.id = %state.id
            );
        }
        while let Some(resolution) = candidate_resolution {
            drop(states);
            resolution.completed().await;
            states = self.session_states.write().await;
            if states
                .get(&peer)
                .is_none_or(|current| current.id != state.id)
            {
                break;
            }
            match self
                .pending_session_candidates
                .resolve_completed(peer, state.id, resolution.id)
            {
                PendingSessionCandidateResolutionOutcome::Final {
                    aborted_with_terminal,
                } => {
                    candidate_aborted_with_terminal = aborted_with_terminal;
                    break;
                }
                PendingSessionCandidateResolutionOutcome::Superseded(resolution) => {
                    candidate_resolution = Some(resolution);
                }
            }
        }
        let still_current = states.get(&peer).is_some_and(|s| s.id == state.id);
        let deferred_pending_call_ended = if still_current && candidate_aborted_with_terminal {
            let snapshot = self.core_state.call_slot.snapshot()?;
            if snapshot.state == CallSlotState::PendingOutgoing
                && snapshot.direct_peer == Some(peer)
                && self.core_state.call_slot.release_if_match(snapshot)?
            {
                Some(CallEndMessage::from_text(peer_goodbye_reason_message(
                    &contact.nickname,
                    GoodbyeReason::SessionStopped,
                )))
            } else {
                None
            }
        } else {
            None
        };
        if still_current {
            // this session still owns the connection — close it before tearing down our
            // per-session state
            connection.close(VarInt::from_u32(0), &[]);
            // release any pending negotiation owned by this session
            // A parked accept prompt owns the pending generation until the caller's
            // replacement session adopts it or the park expires and releases it.
            if !self.pending_accept_transfers.holds(peer) {
                self.core_state
                    .call_slot
                    .release_if_pending_for_peer(peer)?;
            }
            states.remove(&peer);
            // clean up output volume state
            self.core_state.reset_peer_output_volume(&contact.peer_id)?;
        } else {
            debug!(
                event = "session_cleanup_skipped_replaced",
                peer.id = %peer,
                session.id = %state.id
            );
        }
        drop(states);

        if let Some(message) = deferred_pending_call_ended {
            warn!(event = "session_error_while_call_pending_candidate_aborted");
            self.callbacks
                .call_state(CallState::CallEnded(message.into_string(), true))
                .await;
        }

        // avoid sending session statuses for dummy contacts
        if still_current && !contact.is_room_only {
            if matches!(ended_status, SessionStatus::Refused { .. }) {
                warn!(event = "session_ended_refused", peer.id = %peer, status = ?ended_status);
            }
            self.emit_session_closed(peer, session_generation, ended_status)
                .await;
        }
        if still_current {
            self.request_room_reconcile();
        }

        info!(event = "session_cleaned_up", session.id = %state.id);
        Ok(())
    }

    /// Runs session_inner as many times as needed, performs cleanup if needed
    #[instrument(
        name = "session.run",
        skip_all,
        fields(
            peer.id = %peer,
            session.id = %state.id,
            peer.nickname = %contact.nickname,
            session.role = field::Empty
        )
    )]
    async fn session_outer(
        &self,
        peer: PublicKey,
        connection: &Connection,
        state: &Arc<SessionState>,
        contact: &Contact,
        mut message_channel: (Sender<ProtocolMessage>, Receiver<ProtocolMessage>),
        retained_transport: Option<SessionTransport>,
    ) -> Result<()> {
        let uses_retained_transport = retained_transport.is_some();
        let transport = match retained_transport {
            Some(transport) => transport,
            None => {
                let stream_result = if connection.side().is_client() {
                    Span::current().record("session.role", "dialer");
                    connection.open_bi().await
                } else {
                    Span::current().record("session.role", "listener");
                    connection.accept_bi().await
                };

                match stream_result {
                    Ok(streams) => SessionTransport::new(streams),
                    Err(error) => {
                        error!(event = "session_stream_failure", error = ?error, peer.id = %peer);
                        return Ok(());
                    }
                }
            }
        };

        // controls keep alive messages
        let mut keep_alive = interval(KEEP_ALIVE);
        if uses_retained_transport {
            keep_alive.reset();
        }
        let SessionTransport {
            mut send,
            mut recv,
            buffered_message,
        } = transport;

        // The user hung up on an offer to this peer while a collision was replacing the
        // session that carried it, so the hang-up may never have reached the peer, whose
        // prompt is then parked waiting for a re-drive. Withdraw the offer first thing.
        if self.withdrawn_offers.take(peer) {
            info!(event = "withdrawn_offer_goodbye_sent", peer.id = %peer, session.id = %state.id);
            if let Err(error) = write_message(&mut send, &ProtocolMessage::goodbye()).await {
                warn!(event = "withdrawn_offer_goodbye_failed", ?error, peer.id = %peer);
            }
        }

        // the dialer for room sessions always starts a call
        if self.is_in_room(&peer).await && connection.side().is_client() {
            state.start_call.notify_one();
        } else {
            // Re-arm a pending outgoing call intent that may have been notified to a stale
            // session for this peer. Without this, a session-collision replacement loses the
            // user's start_call intent
            match self.core_state.call_slot.snapshot()? {
                snapshot
                    if snapshot.state == CallSlotState::PendingOutgoing
                        && snapshot.direct_peer == Some(peer) =>
                {
                    info!(
                        event = "session_rearmed_pending_outgoing",
                        peer.id = %peer,
                        session.id = %state.id
                    );
                    if is_session_still_current(&self.session_states, peer, state.id).await {
                        state.start_call.notify_one();
                    }
                }
                _ => {}
            }
        }

        let mut io = SessionIo {
            send: &mut send,
            recv: &mut recv,
            connection,
            state,
            message_channel: &mut message_channel,
            keep_alive: &mut keep_alive,
            buffered_message,
        };

        loop {
            let result = self.session_inner(contact, &mut io).await;

            match (result, contact.is_room_only) {
                // the session was stopped
                (Ok(false), _) => break,
                // room only sessions never continue
                (Ok(true), true) => {
                    info!(event = "session_room_only_completed", peer.id = %contact.peer_id);
                    break;
                }
                // normal session continue
                (Ok(true), false) => {
                    debug!(event = "session_continuing_after_call");
                }
                (Err(error), room_only) => {
                    let peer = contact.peer_id;
                    let call_slot = &self.core_state.call_slot;
                    let in_room = self.is_in_room(&peer).await;
                    // A critical transport error with a pending outgoing call is usually a
                    // dial glare: the peer's collision winner tore down this session's
                    // connection, and the replacement session is already on its way. Give it
                    // a brief window to arrive — the still-current check below then skips
                    // terminalization and the replacement re-drives the call — instead of
                    // ending the call just before the replacement installs. When a deferred
                    // candidate is already parked on this session, the existing candidate
                    // resolution owns preservation and must not be delayed.
                    if matches!(call_slot.current(), CallSlotState::PendingOutgoing)
                        && error.is_session_critical()
                        && self
                            .pending_session_candidates
                            .resolution_for(peer, state.id)
                            .is_none()
                    {
                        self.wait_for_pending_outgoing_replacement(
                            peer,
                            state.id,
                            Instant::now() + PENDING_OUTGOING_REPLACEMENT_GRACE,
                        )
                        .await;
                    }
                    // Snapshot state + owning peer in one lock acquisition; a split read could
                    // observe a newer call's slot between the two checks and incorrectly release it.
                    let call_ended = {
                        let session_states = self.session_states.read().await;
                        let snapshot = call_slot.snapshot()?;
                        let replacement_pending = snapshot.state == CallSlotState::PendingOutgoing
                            && error.is_session_critical()
                            && self
                                .pending_session_candidates
                                .claim_terminal_resolution(peer, state.id)
                                .is_some();
                        if session_states
                            .get(&peer)
                            .map(|session| session.id == state.id)
                            .unwrap_or(false)
                            && !room_only
                            && !in_room
                            && snapshot.direct_peer == Some(peer)
                        {
                            if let Some(payload) = match snapshot.state {
                                CallSlotState::ActiveDirect => Some((
                                    CallEndMessage::from_error(&error),
                                    false,
                                    "session_error_while_call_active",
                                )),
                                CallSlotState::PendingOutgoing
                                    if error.is_session_critical() && !replacement_pending =>
                                {
                                    Some((
                                        CallEndMessage::from_text(peer_goodbye_reason_message(
                                            &contact.nickname,
                                            GoodbyeReason::SessionStopped,
                                        )),
                                        true,
                                        "session_error_while_call_pending",
                                    ))
                                }
                                _ => None,
                            } && call_slot.release_if_match(snapshot)?
                            {
                                Some(payload)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    };
                    if let Some((message, remote, event)) = call_ended {
                        warn!(event, ?error);
                        self.callbacks
                            .call_state(CallState::CallEnded(message.into_string(), remote))
                            .await;
                    }

                    if room_only || error.is_session_critical() {
                        // session cannot recover from these errors
                        error!(event = "session_error_critical", ?error);
                        break;
                    } else {
                        warn!(event = "session_error_recoverable", ?error);
                    }
                }
            }
        }
        Ok(())
    }

    /// Routes a negotiated call into [`room_handshake`] or [`call_handshake`] depending on call kind.
    ///
    /// On [`HandshakeDispatch::Completed`] the caller must call [`finalize_handshake_success`].
    async fn perform_call_handshake_dispatch(
        &self,
        io: &mut SessionIo<'_>,
        pending_slot: &mut Option<PendingDirectCallSlot<'_>>,
        call_state: EarlyCallState,
        expected_room_hash: Option<u64>,
    ) -> Result<HandshakeDispatch> {
        if let Some(expected_room_hash) = expected_room_hash {
            self.room_handshake(
                io.send,
                io.recv,
                io.connection,
                call_state,
                io.state,
                expected_room_hash,
            )
            .await?;
            Ok(HandshakeDispatch::Completed)
        } else if let Some(_slot) = pending_slot.take() {
            match self
                .call_handshake(
                    io.send,
                    io.recv,
                    io.connection,
                    &mut io.message_channel.1,
                    io.state,
                    call_state,
                )
                .await
            {
                Ok(()) => Ok(HandshakeDispatch::Completed),
                Err(error) if error.is_session_stopped() => Ok(HandshakeDispatch::SessionStopped),
                Err(error) => Err(error),
            }
        } else {
            Ok(HandshakeDispatch::Completed)
        }
    }

    /// Decides how to claim the call slot for an incoming `Hello` before accept/reject negotiation.
    async fn acquire_incoming_call_slot<'a>(
        &self,
        send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
        connection: &Connection,
        call_slot: &'a CallSlot,
        peer: PublicKey,
        session_id: Uuid,
        room: IncomingRoomDecision,
    ) -> Result<IncomingSlotDecision<'a>> {
        // Three cases: matching room call (peer already in our room) -> room handshake;
        // mismatched room call -> reject; direct call -> try to acquire the direct call slot.
        if room.is_in_room && room.peer_room_hash == room.local_room_hash {
            Ok(IncomingSlotDecision::RoomMatch)
        } else if room.peer_room_hash.is_some() {
            info!(event = "room_call_rejected_not_in_room");
            write_message(send, &ProtocolMessage::Reject).await?;
            Ok(IncomingSlotDecision::RejectedNotInRoom)
        } else {
            // Keep the map read lock through acquisition so a replacement cannot become
            // current between validation and taking over a matching pending generation.
            let states = self.session_states.read().await;
            if states
                .get(&peer)
                .is_none_or(|session| session.id != session_id)
            {
                // see IncomingSlotDecision::StaleSession
                info!(event = "incoming_call_skipped_stale_session", peer.id = %peer);
                if states.get(&peer).is_none() {
                    connection.close(VarInt::from_u32(0), &[]);
                }
                return Ok(IncomingSlotDecision::StaleSession);
            }
            let slot = PendingDirectCallSlot::try_acquire_incoming(call_slot, peer)?;
            drop(states);
            if let Some(slot) = slot {
                return Ok(IncomingSlotDecision::Acquired(slot));
            }
            // A direct call with this same peer can only hold the slot from a session this
            // one replaced, since this session is here negotiating. That call is ending
            // with its session, so wait for it rather than answering the caller's
            // re-driven offer with Busy.
            let owner = call_slot.snapshot()?;
            if owner.state == CallSlotState::ActiveDirect && owner.direct_peer == Some(peer) {
                info!(event = "incoming_call_waiting_for_superseded_call", peer.id = %peer);
                _ = timeout(
                    SUPERSEDED_CALL_RELEASE_TIMEOUT,
                    call_slot.wait_for_release(owner),
                )
                .await;
                let states = self.session_states.read().await;
                if states
                    .get(&peer)
                    .is_none_or(|session| session.id != session_id)
                {
                    info!(event = "incoming_call_skipped_stale_session", peer.id = %peer);
                    return Ok(IncomingSlotDecision::StaleSession);
                }
                let slot = PendingDirectCallSlot::try_acquire_incoming(call_slot, peer)?;
                drop(states);
                if let Some(slot) = slot {
                    return Ok(IncomingSlotDecision::Acquired(slot));
                }
            }
            info!(event = "call_busy_sent_call_already_active");
            write_message(send, &ProtocolMessage::Busy).await?;
            Ok(IncomingSlotDecision::Busy)
        }
    }

    /// Handles one protocol message received while awaiting `HelloAck` on an outgoing call.
    async fn handle_outgoing_hello_response(
        &self,
        io: &mut SessionIo<'_>,
        args: &OutgoingCallArgs<'_>,
        call_state: &mut EarlyCallState,
        pending_slot: &mut Option<PendingDirectCallSlot<'_>>,
        message: ProtocolMessage,
        hello_deadline: Instant,
    ) -> Result<HelloResponse> {
        let is_in_room = args.room_hash.is_some();
        match message {
            ProtocolMessage::HelloAck { audio_header } => {
                if !audio_header.is_valid() {
                    warn!(event = "invalid_audio_header_rejected");
                    write_message(io.send, &ProtocolMessage::Reject).await?;
                    return Ok(HelloResponse::EndedSilently);
                };

                // Our own dial is about to replace this session through the collision
                // tiebreaker. Starting the call here would end it with the session, so
                // hold the answer until the dial lands (the offer is then re-driven on
                // the replacement, where the callee's answer carries over) or fails.
                if !is_in_room && self.winning_dial_in_flight(args.contact.peer_id).await {
                    let peer = args.contact.peer_id;
                    info!(event = "hello_ack_held_for_winning_dial", peer.id = %peer);
                    let hung_up = select! {
                        _ = self.wait_for_winning_dial(peer) => false,
                        _ = io.state.stop_session.cancelled() => false,
                        _ = io.state.end_call_requested(&self.core_state.call_slot) => true,
                    };
                    let replaced = io.state.stop_session.is_cancelled()
                        || !is_session_still_current(&self.session_states, peer, io.state.id).await;
                    if replaced {
                        send_session_stopped_goodbye(io.send, io.state).await;
                        release_pending(&self.session_states, peer, io.state.id, pending_slot)
                            .await?;
                        return Ok(HelloResponse::SessionStopped);
                    }
                    if hung_up {
                        _ = write_message(io.send, &ProtocolMessage::goodbye()).await;
                        return Ok(HelloResponse::EndedSilently);
                    }
                }

                call_state.remote_configuration = audio_header;
                match self
                    .perform_call_handshake_dispatch(
                        io,
                        pending_slot,
                        call_state.clone(),
                        args.room_hash,
                    )
                    .await?
                {
                    HandshakeDispatch::Completed => {
                        io.keep_alive.reset();
                        Ok(HelloResponse::Completed)
                    }
                    HandshakeDispatch::SessionStopped => Ok(HelloResponse::SessionStopped),
                }
            }
            ProtocolMessage::Goodbye { reason } => {
                // A session-stopped goodbye means the peer's session was torn down
                // mid-negotiation; in a dial glare its replacement session is already
                // on its way and re-drives the call, so give it the same brief window
                // the transport-error path gets before treating this as terminal.
                // A replaced peer has already established its replacement dial, which
                // can take far longer than that window to finish on this side over a
                // relay, so the offer waits for it until its own deadline.
                let replacement_deadline = match reason {
                    GoodbyeReason::SessionReplaced => Some(hello_deadline),
                    GoodbyeReason::SessionStopped => {
                        Some(Instant::now() + PENDING_OUTGOING_REPLACEMENT_GRACE)
                    }
                    _ => None,
                };
                if let Some(deadline) = replacement_deadline {
                    let wait = select! {
                        wait = self.wait_for_pending_outgoing_replacement(
                            args.contact.peer_id,
                            io.state.id,
                            deadline,
                        ) => wait,
                        _ = io.state.end_call_requested(&self.core_state.call_slot) => {
                            info!(event = "end_call_notified_waiting_replacement");
                            return Ok(HelloResponse::EndedSilently);
                        }
                        _ = io.state.stop_session.cancelled() => {
                            info!(event = "session_stopped_waiting_replacement");
                            release_pending(
                                &self.session_states,
                                args.contact.peer_id,
                                io.state.id,
                                pending_slot,
                            )
                            .await?;
                            return Ok(HelloResponse::SessionStopped);
                        }
                    };
                    match wait {
                        PendingOutgoingWait::Replaced => {
                            info!(event = "goodbye_superseded_by_replacement", peer.id = %args.contact.peer_id);
                            return Ok(HelloResponse::EndedSilently);
                        }
                        PendingOutgoingWait::CandidateRegistered => {
                            info!(event = "goodbye_preserved_for_candidate", peer.id = %args.contact.peer_id);
                            self.pending_session_candidates
                                .claim_terminal_resolution(args.contact.peer_id, io.state.id);
                            return Ok(HelloResponse::SessionStopped);
                        }
                        PendingOutgoingWait::Elapsed => {}
                    }
                }
                Ok(HelloResponse::EndedWith(peer_goodbye_reason_message(
                    &args.contact.nickname,
                    reason,
                )))
            }
            // Peer-level rejection ends only this room negotiation; other peers remain connected.
            ProtocolMessage::Reject | ProtocolMessage::Busy if is_in_room => {
                info!(event = "room_peer_rejected_or_busy_during_negotiation");
                Ok(HelloResponse::EndedSilently)
            }
            ProtocolMessage::Reject => {
                info!(event = "call_not_accepted");
                Ok(HelloResponse::EndedWith(peer_not_accepted_message(
                    &args.contact.nickname,
                )))
            }
            ProtocolMessage::Busy => {
                info!(event = "call_peer_busy");
                Ok(HelloResponse::EndedWith(peer_busy_message(
                    &args.contact.nickname,
                )))
            }
            ProtocolMessage::KeepAlive => Ok(HelloResponse::Continue),
            // Simultaneous dial: both sides sent Hello before receiving the other's. The lower peer-id
            // yields and accepts the incoming Hello as if it were the callee.
            ProtocolMessage::Hello { audio_header, .. } => {
                // We are the lower peer -> we lose the tiebreaker -> accept their Hello here
                // (mirrors negotiate_incoming_call's HelloAck path). Otherwise, we win and keep
                // waiting for their HelloAck.
                if self.peer_id().await < args.contact.peer_id {
                    info!(event = "simultaneous_dial_detected_yielding");
                    if !audio_header.is_valid() {
                        warn!(event = "invalid_audio_header_rejected");
                        write_message(io.send, &ProtocolMessage::Reject).await?;
                        Ok(HelloResponse::EndedSilently)
                    } else {
                        call_state.remote_configuration = audio_header;
                        write_message(
                            io.send,
                            &ProtocolMessage::HelloAck {
                                audio_header: call_state.local_configuration.clone(),
                            },
                        )
                        .await?;

                        match self
                            .perform_call_handshake_dispatch(
                                io,
                                pending_slot,
                                call_state.clone(),
                                args.room_hash,
                            )
                            .await?
                        {
                            HandshakeDispatch::Completed => {
                                io.keep_alive.reset();
                                Ok(HelloResponse::Completed)
                            }
                            HandshakeDispatch::SessionStopped => Ok(HelloResponse::SessionStopped),
                        }
                    }
                } else {
                    info!(event = "simultaneous_dial_detected_winning");
                    Ok(HelloResponse::Continue)
                }
            }
            message if is_in_room => {
                warn!(event = "room_hello_ack_flow_unexpected_message", ?message);
                Ok(HelloResponse::EndedSilently)
            }
            message => {
                warn!(event = "hello_ack_flow_unexpected_message", ?message);
                Ok(HelloResponse::EndedWith(peer_unexpected_message(
                    &args.contact.nickname,
                )))
            }
        }
    }

    /// Negotiates an incoming call after `session_inner` has parsed and validated a peer `Hello`.
    ///
    /// Handles room vs direct routing, the accept prompt for direct calls, accept/reject/busy
    /// responses, and on success transitions into [`room_handshake`] or [`call_handshake`].
    ///
    /// Pre-condition: the peer `Hello` is already validated by the caller.
    /// Post-condition: on all returns except [`IncomingNegotiationOutcome::HandshakeComplete`],
    /// the global call slot is idle or in [`CallSlotState::RoomCall`].
    async fn negotiate_incoming_call(
        &self,
        io: &mut SessionIo<'_>,
        args: IncomingCallArgs<'_>,
    ) -> Result<IncomingNegotiationOutcome> {
        let peer = args.contact.peer_id;
        let call_slot = &self.core_state.call_slot;
        let mut pending_slot = None;
        let mut cancel_prompt = None;
        let mut accept_handle = None;
        let mut prompt_generation = None;
        let mut answer_transferred = false;

        // Honor cancellation before acquiring any pending direct-call slot
        if io.state.stop_session.is_cancelled() {
            info!(event = "incoming_call_cancelled_before_acquire");
            return Ok(IncomingNegotiationOutcome::SessionStopped);
        }

        match self
            .acquire_incoming_call_slot(
                io.send,
                io.connection,
                call_slot,
                peer,
                io.state.id,
                IncomingRoomDecision {
                    is_in_room: args.is_in_room,
                    peer_room_hash: args.peer_room_hash,
                    local_room_hash: args.local_room_hash,
                },
            )
            .await?
        {
            IncomingSlotDecision::RoomMatch => {}
            IncomingSlotDecision::RejectedNotInRoom | IncomingSlotDecision::Busy => {
                return Ok(IncomingNegotiationOutcome::ContinueSession);
            }
            // `StaleSession` is terminal for the session task: this session is no longer the
            // current map entry for the peer (replaced by a collision winner or drained by
            // `reset_sessions`), so processing further messages on it is pointless and risks
            // acting on stale state. Unlike `Busy` — a transient state for a still-valid
            // session that may legitimately receive more traffic — a stale session exits
            // the session loop without writing a wire response. The dialer is informed via
            // connection teardown: if a fresh session exists for the peer it owns/closes
            // the relevant connection and serves the dialer on its own connection; if no
            // fresh session exists, `acquire_incoming_call_slot` already closed this
            // connection so the dialer sees a transport close instead of waiting the
            // full `HELLO_TIMEOUT` for a `HelloAck` that will never come.
            IncomingSlotDecision::StaleSession => {
                return Ok(IncomingNegotiationOutcome::SessionStopped);
            }
            IncomingSlotDecision::Acquired(slot) => {
                // An outbound collision winner may have displaced a prompt for this peer;
                // adopt it so the user's open prompt continues on this session. Validate
                // against the live slot snapshot: a matched generation carries no snapshot
                // on the slot guard even though the generation was preserved.
                let transferred = self
                    .pending_accept_transfers
                    .take_valid(peer, self.core_state.call_slot.snapshot().ok());
                prompt_generation = slot.release_snapshot;
                pending_slot = Some(slot);
                if let Some(transfer) = transferred {
                    info!(event = "accept_prompt_transferred", peer.id = %peer);
                    cancel_prompt = Some(transfer.cancel);
                    accept_handle = Some(transfer.handle);
                } else if self.accepted_answers.take_matching(peer, args.offer_id) {
                    // The user already accepted this same offer on a session that a dial
                    // collision replaced; answer the caller's re-driven offer instead of
                    // prompting again.
                    info!(event = "accepted_answer_transferred", peer.id = %peer);
                    answer_transferred = true;
                } else {
                    // Only direct calls show an accept prompt; room calls auto-accept.
                    let cancel = Arc::new(Notify::new());
                    accept_handle = Some(self.callbacks.get_accept_handle(
                        &args.contact.id,
                        args.other_ringtone,
                        &cancel,
                    ));
                    cancel_prompt = Some(cancel);
                }
            }
        }

        let cancel_prompt_clone = cancel_prompt.clone();
        let mut prompt_guard = accept_handle.map(|handle| {
            AcceptPromptGuard::new(
                self.pending_accept_transfers.clone(),
                self.core_state.call_slot.clone(),
                Arc::clone(io.state),
                peer,
                prompt_generation,
                handle,
                cancel_prompt_clone.clone().expect("prompt cancel missing"),
            )
        });
        let has_prompt = prompt_guard.is_some();
        let accept_future = async {
            if let Some(guard) = prompt_guard.as_mut() {
                select! {
                    accept_result = guard.handle_mut() => accept_result,
                    _ = io.state.start_call.notified() => {
                        // Local user pressed "accept" via start_call before the platform prompt resolved;
                        // cancel the prompt and proceed.
                        info!(event = "call_started_while_prompting");
                        if let Some(cancel) = cancel_prompt_clone {
                            cancel.notify_one();
                        }
                        Ok(true)
                    },
                }
            } else {
                Ok(true)
            }
        };

        select! {
            _ = io.state.stop_session.cancelled() => {
                info!(event = "session_stopped_during_accept_prompt");
                // dropping `prompt_guard` parks the prompt for adoption when this session
                // was displaced by an outbound collision winner, and cancels it otherwise.
                // Park before telling the caller, whose offer is then re-driven on the
                // replacement.
                drop(prompt_guard);
                abort_negotiation_session_stopped(
                    &self.session_states,
                    peer,
                    io.state,
                    io.send,
                    &mut pending_slot,
                )
                .await?;
                Ok(IncomingNegotiationOutcome::SessionStopped)
            }
            _ = io.state.end_call_requested(call_slot), if has_prompt => {
                // The local user hung up on the ringing offer: decline it so the caller
                // hears back at once and the pending slot is free when `end_call` returns.
                info!(event = "accept_prompt_declined_by_end_call", peer.id = %peer);
                if let Some(guard) = prompt_guard.as_mut() {
                    guard.disarm();
                }
                release_pending(
                    &self.session_states,
                    peer,
                    io.state.id,
                    &mut pending_slot,
                )
                .await?;
                // A hang-up ends this offer even when our own dial replaced the session
                // meanwhile; the release only matches this negotiation's generation.
                if let Some(slot) = pending_slot.take() {
                    slot.release()?;
                }
                if let Some(cancel) = cancel_prompt.as_ref() {
                    cancel.notify_one();
                }
                write_message(io.send, &ProtocolMessage::Reject).await?;
                Ok(IncomingNegotiationOutcome::ContinueSession)
            }
            _ = sleep(HELLO_TIMEOUT) => {
                // An open offer cannot outlive the caller's own negotiation timeout;
                // without this, a prompt whose caller died after a collision transfer
                // would wait on user input forever.
                info!(event = "accept_prompt_offer_expired", peer.id = %peer);
                if let Some(cancel) = cancel_prompt.as_ref() {
                    cancel.notify_one();
                }
                if let Some(guard) = prompt_guard.as_mut() {
                    guard.disarm();
                }
                release_pending(
                    &self.session_states,
                    peer,
                    io.state.id,
                    &mut pending_slot,
                )
                .await?;
                Ok(IncomingNegotiationOutcome::ContinueSession)
            }
            accept_result = accept_future => {
                if let Some(guard) = prompt_guard.as_mut() {
                    guard.disarm();
                }
                let accepted = match accept_result {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        // The platform prompt task died without answering. Give up the
                        // pending generation and decline before reporting the failure;
                        // nothing else owns it once this negotiation returns.
                        error!(event = "accept_prompt_task_failed", ?error);
                        release_pending(
                            &self.session_states,
                            peer,
                            io.state.id,
                            &mut pending_slot,
                        )
                        .await?;
                        if let Some(cancel) = cancel_prompt.as_ref() {
                            cancel.notify_one();
                        }
                        _ = write_message(io.send, &ProtocolMessage::Reject).await;
                        return Err(error.into());
                    }
                };
                if !accepted {
                    if io.state.stop_session.is_cancelled() {
                        abort_negotiation_session_stopped(
                            &self.session_states,
                            peer,
                            io.state,
                            io.send,
                            &mut pending_slot,
                        )
                        .await?;
                        return Ok(IncomingNegotiationOutcome::SessionStopped);
                    }
                    write_message(io.send, &ProtocolMessage::Reject).await?;
                    release_pending(
                        &self.session_states,
                        peer,
                        io.state.id,
                        &mut pending_slot,
                    )
                    .await?;
                    return Ok(IncomingNegotiationOutcome::ContinueSession);
                }

                // Keep the user's answer to this offer: if a dial collision replaces this
                // session, the caller re-drives the same offer on the replacement, which
                // applies this answer.
                if prompt_guard.is_some() || answer_transferred {
                    self.accepted_answers.record(peer, args.offer_id);
                }

                match self.setup_call(peer).await {
                    Ok(mut call_state) => {
                        call_state.remote_configuration = args.remote_audio_header;
                        // The accept prompt can span a session collision; answering on a
                        // replaced session strands the caller (its re-driven Hello lands on
                        // the replacement, which no longer owns this negotiation). Release
                        // without a goodbye: the stale session's connection teardown already
                        // informs the caller through its critical-error path, and an
                        // explicit session-stopped goodbye is re-driven as "superseded"
                        // forever while collisions keep replacing sessions.
                        if !is_session_still_current(
                            &self.session_states,
                            peer,
                            io.state.id,
                        )
                        .await
                        {
                            release_pending(
                                &self.session_states,
                                peer,
                                io.state.id,
                                &mut pending_slot,
                            )
                            .await?;
                            return Ok(IncomingNegotiationOutcome::SessionStopped);
                        }
                        // Our own dial is about to replace this session through the
                        // collision tiebreaker. A HelloAck here would start the call on a
                        // session that ends with it, so hold it until the dial lands (the
                        // caller then re-drives the offer on the replacement, which applies
                        // the recorded answer) or fails.
                        if args.peer_room_hash.is_none() && self.winning_dial_in_flight(peer).await
                        {
                            info!(event = "hello_ack_held_for_winning_dial", peer.id = %peer);
                            select! {
                                _ = self.wait_for_winning_dial(peer) => {}
                                _ = io.state.stop_session.cancelled() => {}
                            }
                            if io.state.stop_session.is_cancelled()
                                || !is_session_still_current(
                                    &self.session_states,
                                    peer,
                                    io.state.id,
                                )
                                .await
                            {
                                abort_negotiation_session_stopped(
                                    &self.session_states,
                                    peer,
                                    io.state,
                                    io.send,
                                    &mut pending_slot,
                                )
                                .await?;
                                return Ok(IncomingNegotiationOutcome::SessionStopped);
                            }
                        }
                        write_message(
                            io.send,
                            &ProtocolMessage::HelloAck {
                                audio_header: call_state.local_configuration.clone(),
                            },
                        )
                        .await?;

                        match self
                            .perform_call_handshake_dispatch(
                                io,
                                &mut pending_slot,
                                call_state,
                                args.peer_room_hash,
                            )
                            .await?
                        {
                            HandshakeDispatch::Completed => {
                                io.keep_alive.reset();
                                Ok(IncomingNegotiationOutcome::HandshakeComplete)
                            }
                            HandshakeDispatch::SessionStopped => {
                                Ok(IncomingNegotiationOutcome::SessionStopped)
                            }
                        }
                    }
                    Err(error) => {
                        error!(event = "setup_call_failed", ?error);
                        let message = CallEndMessage::from_error(&error);
                        // Release local ownership before the best-effort peer notification.
                        // A closed control stream must not leave the direct-call slot pending.
                        release_pending(
                            &self.session_states,
                            peer,
                            io.state.id,
                            &mut pending_slot,
                        )
                        .await?;
                        self.callbacks
                            .call_state(CallState::CallEnded(message.into_string(), false))
                            .await;
                        _ = write_message(
                            io.send,
                            &ProtocolMessage::Goodbye {
                                reason: GoodbyeReason::AudioDeviceError,
                            },
                        )
                        .await;
                        Err(error)
                    }
                }
            }
            result = read_session_message(&mut io.buffered_message, io.recv) => {
                // The caller's session was replaced by its own collision winner, which
                // re-drives this call on the replacement. Keep the prompt and its pending
                // generation parked for that session instead of treating it as a hang-up.
                if matches!(
                    result,
                    Ok(ProtocolMessage::Goodbye {
                        reason: GoodbyeReason::SessionStopped | GoodbyeReason::SessionReplaced
                    })
                ) && pending_slot.is_some()
                    && let Some(guard) = prompt_guard.as_mut()
                {
                    info!(event = "accept_prompt_parked_for_caller_replacement", peer.id = %peer);
                    guard.park_for_replacement();
                    // Returning without `release_pending` leaves the pending generation to the
                    // parked prompt.
                    return Ok(IncomingNegotiationOutcome::ContinueSession);
                }
                // Receiving any message during the accept prompt means the caller hung up (Goodbye)
                // or sent something out-of-protocol; abort negotiation but keep the session alive.
                release_pending(
                    &self.session_states,
                    peer,
                    io.state.id,
                    &mut pending_slot,
                )
                .await?;
                // A plain goodbye is the caller hanging up on this offer. When our own dial
                // replaced this session meanwhile, `release_pending` keeps the generation for
                // the replacement, but no re-drive is coming: drop the prompt instead of
                // parking it, and release the generation (a newer call keeps its slot, as
                // the release only matches this negotiation's snapshot).
                if matches!(
                    result,
                    Ok(ProtocolMessage::Goodbye {
                        reason: GoodbyeReason::None
                    })
                ) {
                    if let Some(guard) = prompt_guard.as_mut() {
                        guard.disarm();
                    }
                    if let Some(slot) = pending_slot.take() {
                        slot.release()?;
                    }
                }
                if let Some(cancel) = cancel_prompt {
                    cancel.notify_one();
                }
                let message = result?;
                warn!(event = "accept_prompt_interrupted_by_message", ?message);
                Ok(IncomingNegotiationOutcome::ContinueSession)
            }
        }
    }

    /// Negotiates an outgoing call when the local user starts a call via [`SessionState::start_call`].
    ///
    /// Sends `Hello`, awaits `HelloAck` under a (possibly ringtone-extended) timeout, and resolves
    /// simultaneous-dial collisions using the peer-id tiebreaker in [`should_keep_new_session`].
    async fn negotiate_outgoing_call(
        &self,
        io: &mut SessionIo<'_>,
        args: OutgoingCallArgs<'_>,
    ) -> Result<OutgoingNegotiationOutcome> {
        let peer = args.contact.peer_id;
        let call_slot = &self.core_state.call_slot;
        let is_in_room = args.room_hash.is_some();
        let mut pending_slot = None;

        // Honor cancellation before acquiring any pending direct-call slot
        if io.state.stop_session.is_cancelled() {
            info!(event = "outgoing_call_cancelled_before_acquire");
            return Ok(OutgoingNegotiationOutcome::SessionStopped);
        } else if is_in_room {
            if call_slot.current() != CallSlotState::RoomCall {
                warn!(event = "outgoing_room_call_without_room_slot");
                return Ok(OutgoingNegotiationOutcome::CallEnded);
            }
        } else {
            match self
                .acquire_outgoing_call_slot(call_slot, peer, io.state.id, &io.state.stop_session)
                .await?
            {
                OutgoingSlotDecision::SessionStopped => {
                    info!(event = "outgoing_call_cancelled_before_acquire");
                    return Ok(OutgoingNegotiationOutcome::SessionStopped);
                }
                OutgoingSlotDecision::StaleSession => {
                    // `start_call` notified this session just before a collision replaced
                    // it. The replacement re-arms the pending outgoing call and connects it,
                    // so reporting "already active" from here would contradict that call.
                    let snapshot = call_slot.snapshot()?;
                    if snapshot.state == CallSlotState::PendingOutgoing
                        && snapshot.direct_peer == Some(peer)
                        && session_relation(&self.session_states, peer, io.state.id).await
                            == SessionRelation::Replaced
                    {
                        info!(event = "outgoing_call_left_to_replacement", peer.id = %peer);
                        return Ok(OutgoingNegotiationOutcome::CallEnded);
                    }
                    info!(event = "outgoing_call_skipped_stale_session", peer.id = %peer);
                    let message = CallEndMessage::from_text(CALL_END_ALREADY_ACTIVE);
                    self.callbacks
                        .call_state(CallState::CallEnded(message.into_string(), true))
                        .await;
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
                OutgoingSlotDecision::Acquired(slot) => pending_slot = Some(slot),
                OutgoingSlotDecision::Busy => {
                    warn!(event = "call_slot_busy_outgoing", peer.id = %peer);
                    let message = CallEndMessage::from_text(CALL_END_ALREADY_ACTIVE);
                    self.callbacks
                        .call_state(CallState::CallEnded(message.into_string(), true))
                        .await;
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
            }
        }

        let other_ringtone = self.load_ringtone().await;
        let offer_id = self.outgoing_offers.offer_for(
            pending_slot
                .as_ref()
                .and_then(|slot| slot.release_snapshot)
                .map(|snapshot| snapshot.generation),
        );
        // a new offer supersedes any earlier one we withdrew from this peer
        self.withdrawn_offers.clear(peer);
        let mut call_state = match self.setup_call(peer).await {
            Ok(state) => state,
            Err(error) => {
                let message = CallEndMessage::from_error(&error);
                self.callbacks
                    .call_state(CallState::CallEnded(message.into_string(), false))
                    .await;
                release_pending(&self.session_states, peer, io.state.id, &mut pending_slot).await?;
                return Err(error);
            }
        };
        // Extend the timeout when we're sending a custom ringtone so the callee's device has time
        // to download and play it before deciding.
        let hello_timeout = HELLO_TIMEOUT
            + if other_ringtone.is_some() {
                Duration::from_secs(10)
            } else {
                Default::default()
            };
        write_message(
            io.send,
            &ProtocolMessage::Hello {
                ringtone: other_ringtone,
                audio_header: call_state.local_configuration.clone(),
                room_hash: args.room_hash,
                offer_id,
            },
        )
        .await?;
        info!(event = "outgoing_negotiation_waiting_hello_ack", peer.id = %peer);
        // Fix the deadline once: messages that keep the negotiation going (KeepAlive in
        // particular, sent on the same period as HELLO_TIMEOUT) must not restart it.
        let hello_deadline = Instant::now() + hello_timeout;

        // Set when a Goodbye arrives mid-negotiation: a room teardown goodbye from the
        // previous generation can cross with a fresh join (end_call followed by an
        // immediate rejoin), so goodbyes no longer terminate the negotiation outright.
        // The peer's affirmative response (HelloAck/Hello) gets until this deadline to
        // arrive; only an elapsed deadline ends the negotiation silently.
        let mut room_goodbye_grace_deadline: Option<Instant> = None;

        loop {
            select! {
                _ = io.state.stop_session.cancelled() => {
                    info!(event = "session_stopped_waiting_hello_ack");
                    // Send the same replacement goodbye as the end_call branch so the callee
                    // keeps its prompt.
                    if io.state.was_replaced_by_outbound() {
                        send_session_stopped_goodbye(io.send, io.state).await;
                    }
                    release_pending(
                        &self.session_states,
                        peer,
                        io.state.id,
                        &mut pending_slot,
                    )
                    .await?;
                    return Ok(OutgoingNegotiationOutcome::SessionStopped);
                }
                _ = async {
                    match room_goodbye_grace_deadline {
                        Some(deadline) => sleep_until(deadline).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    // No affirmative response followed the goodbye(s): the peer is
                    // genuinely absent from this room, so end the leg silently exactly
                    // as an immediate goodbye did before.
                    info!(event = "room_goodbye_grace_elapsed", peer.id = %peer);
                    release_pending(
                        &self.session_states,
                        peer,
                        io.state.id,
                        &mut pending_slot,
                    )
                    .await?;
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
                _ = io.state.end_call_requested(call_slot) => {
                    info!(event = "end_call_notified_waiting_hello_ack");
                    // When our own collision winner replaced this session, tell the callee
                    // so it keeps its prompt for the call re-driven on the replacement.
                    if io.state.was_replaced_by_outbound() {
                        send_session_stopped_goodbye(io.send, io.state).await;
                    } else {
                        write_message(io.send, &ProtocolMessage::goodbye()).await?;
                    }
                    release_pending(
                        &self.session_states,
                        peer,
                        io.state.id,
                        &mut pending_slot,
                    )
                    .await?;
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
                result = timeout(
                    hello_deadline.saturating_duration_since(Instant::now()),
                    read_session_message(&mut io.buffered_message, io.recv),
                ) => {
                    match result {
                        Err(_elapsed) => {
                            warn!(
                                event = "hello_ack_timeout",
                                hello_timeout_ms = hello_timeout.as_millis() as u64,
                                peer.id = %args.contact.peer_id
                            );
                            release_pending(
                                &self.session_states,
                                peer,
                                io.state.id,
                                &mut pending_slot,
                            )
                            .await?;
                            if !is_in_room {
                                let message = CallEndMessage::from_text(peer_no_response_message(
                                    &args.contact.nickname,
                                ));
                                self.callbacks
                                    .call_state(CallState::CallEnded(message.into_string(), true))
                                    .await;
                            }
                            return Ok(OutgoingNegotiationOutcome::CallEnded);
                        }
                        Ok(Err(error)) => {
                            // critical transport errors terminalize through the
                            // session-error path, which emits CallEnded for a still-pending
                            // call (or skips it when a collision replacement has
                            // installed); releasing here would race ahead of both
                            if !error.is_session_critical() {
                                release_pending(
                                    &self.session_states,
                                    peer,
                                    io.state.id,
                                    &mut pending_slot,
                                )
                                .await?;
                            }
                            return Err(error);
                        }
                        Ok(Ok(message)) => {
                            // In a double hang-up the peer's goodbye for the previous call
                            // crosses ours and can land here, ahead of the peer's answer to
                            // this Hello. A callee never answers a direct Hello with a plain
                            // goodbye, and a dialing peer withdraws its own offer only after
                            // its Hello, so a plain goodbye that comes first is that stale one.
                            let crossing_goodbye = io.state.observe_peer_message(&message);
                            if crossing_goodbye
                                && !is_in_room
                                && matches!(
                                    message,
                                    ProtocolMessage::Goodbye {
                                        reason: GoodbyeReason::None
                                    }
                                )
                            {
                                info!(event = "stale_call_goodbye_ignored", peer.id = %peer);
                                continue;
                            }
                            // Intercept room goodbyes before the handler: one may be a stale
                            // teardown goodbye from the previous room generation, so the
                            // negotiation waits out the grace deadline for an affirmative
                            // response instead of ending on the first goodbye.
                            if is_in_room
                                && matches!(message, ProtocolMessage::Goodbye { .. })
                            {
                                if room_goodbye_grace_deadline.is_none() {
                                    info!(event = "room_goodbye_during_negotiation_grace", peer.id = %peer);
                                    room_goodbye_grace_deadline = Some(
                                        Instant::now() + ROOM_GOODBYE_NEGOTIATION_GRACE,
                                    );
                                } else {
                                    info!(event = "room_goodbye_during_grace_window", peer.id = %peer);
                                }
                                continue;
                            }
                            match self
                                .handle_outgoing_hello_response(
                                    io,
                                    &args,
                                    &mut call_state,
                                    &mut pending_slot,
                                    message,
                                    hello_deadline,
                                )
                                .await?
                            {
                                HelloResponse::Completed => {
                                    return Ok(OutgoingNegotiationOutcome::HandshakeComplete);
                                }
                                HelloResponse::SessionStopped => {
                                    return Ok(OutgoingNegotiationOutcome::SessionStopped);
                                }
                                HelloResponse::EndedWith(message) => {
                                    release_pending(
                                        &self.session_states,
                                        peer,
                                        io.state.id,
                                        &mut pending_slot,
                                    )
                                    .await?;
                                    self.callbacks
                                        .call_state(CallState::CallEnded(message, true))
                                        .await;
                                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                                }
                                HelloResponse::EndedSilently => {
                                    release_pending(
                                        &self.session_states,
                                        peer,
                                        io.state.id,
                                        &mut pending_slot,
                                    )
                                    .await?;
                                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                                }
                                HelloResponse::Continue => continue,
                            }
                        }
                    }
                }
            }
        }
    }

    /// The inner logic of a session that may execute many times
    /// Returns true if the session should continue
    #[instrument(
        name = "session.iter",
        skip_all,
        fields(peer.id = %contact.peer_id, room.hash = field::Empty, room.generation = field::Empty)
    )]
    async fn session_inner(&self, contact: &Contact, io: &mut SessionIo<'_>) -> Result<bool> {
        info!(event = "session_waiting_for_event");

        select! {
            _ = io.state.stop_session.cancelled() => {
                info!(event = "session_stopped");
                Ok(false)
            },
            result = read_session_message(&mut io.buffered_message, io.recv) => {
                info!(event = "session_message_received", ?result);
                let mut other_ringtone = None;
                let remote_audio_header;
                let peer_room_hash;
                let offer_id;
                let message = result?;
                io.state.observe_peer_message(&message);

                match message {
                    ProtocolMessage::Hello { ringtone, audio_header, room_hash, offer_id: offered } => {
                        if !audio_header.is_valid() {
                            warn!(event = "invalid_audio_header_rejected");
                            write_message(io.send, &ProtocolMessage::Reject).await?;
                            return Ok(false);
                        }
                        if !ringtone_is_within_limit(&ringtone) {
                            warn!(
                                event = "oversized_ringtone_rejected",
                                size = ringtone.as_ref().map_or(0, Vec::len),
                                limit = MAX_RINGTONE_LENGTH
                            );
                            write_message(io.send, &ProtocolMessage::Reject).await?;
                            return Ok(false);
                        }

                        remote_audio_header = audio_header;
                        peer_room_hash = room_hash;
                        offer_id = offered;
                        if self.core_state.play_custom_ringtones.load(Relaxed) {
                            other_ringtone = ringtone;
                        }
                    },
                    ProtocolMessage::KeepAlive => return Ok(true),
                    // A goodbye outside any negotiation withdraws an offer whose hang-up
                    // was sent after a collision replaced the session carrying it.
                    ProtocolMessage::Goodbye { .. }
                        if self
                            .pending_accept_transfers
                            .withdraw(contact.peer_id, &self.core_state.call_slot) =>
                    {
                        info!(event = "parked_accept_transfer_withdrawn", peer.id = %contact.peer_id);
                        return Ok(true);
                    }
                    message => {
                        warn!(event = "session_message_unexpected", ?message);
                        return Ok(true);
                    }
                }

                let room_snapshot = self.room_snapshot_for_peer(&contact.peer_id).await;
                let (is_in_room, local_room_hash) = match room_snapshot.local_room_hash {
                    Some(hash) => (room_snapshot.is_in_room, Some(hash)),
                    None if peer_room_hash.is_some() => self
                        .pending_room_negotiation_for_peer(&contact.peer_id)?
                        .map(|pending| (true, Some(pending.expected_room_hash)))
                        .unwrap_or((false, None)),
                    None => (false, None),
                };
                Span::current().record("room.hash", field::debug(local_room_hash));
                Span::current().record("room.generation", room_snapshot.room_generation);
                let outcome = self
                    .negotiate_incoming_call(
                        io,
                        IncomingCallArgs {
                            contact,
                            remote_audio_header,
                            peer_room_hash,
                            other_ringtone,
                            is_in_room,
                            local_room_hash,
                            offer_id,
                        },
                    )
                    .await?;
                Ok(outcome.to_outcome())
            }
            _ = io.state.start_call.notified() => {
                let room_snapshot = self.room_snapshot_for_peer(&contact.peer_id).await;
                Span::current().record("room.hash", field::debug(room_snapshot.local_room_hash));
                Span::current().record("room.generation", room_snapshot.room_generation);
                let outcome = self
                    .negotiate_outgoing_call(
                        io,
                        OutgoingCallArgs {
                            contact,
                            room_hash: room_snapshot.local_room_hash,
                        },
                    )
                    .await?;
                Ok(outcome.to_outcome())
            }
            _ = io.state.reconcile_room_call.notified() => {
                let Some(expected_generation) = io.state.take_room_reconcile_generation() else {
                    debug!(event = "room_reconcile_call_discarded_missing_generation");
                    return Ok(true);
                };
                let room_snapshot = self.room_snapshot_for_peer(&contact.peer_id).await;
                if room_snapshot.room_generation != expected_generation
                    || !self
                        .is_current_room_dial(&contact.peer_id, expected_generation)
                        .await
                {
                    debug!(
                        event = "room_reconcile_call_discarded_stale_generation",
                        expected_room_generation = expected_generation,
                        actual_room_generation = room_snapshot.room_generation
                    );
                    return Ok(true);
                }
                Span::current().record("room.hash", field::debug(room_snapshot.local_room_hash));
                Span::current().record("room.generation", room_snapshot.room_generation);
                let outcome = self
                    .negotiate_outgoing_call(
                        io,
                        OutgoingCallArgs {
                            contact,
                            room_hash: room_snapshot.local_room_hash,
                        },
                    )
                    .await?;
                Ok(outcome.to_outcome())
            }
            _ = io.keep_alive.tick() => {
                debug!(event = "session_keep_alive_sent");
                write_message(io.send, &ProtocolMessage::KeepAlive).await?;
                Ok(true)
            },
        }
    }

    /// Gets everything ready for the call
    #[instrument(
        name = "call.handshake",
        skip_all,
        fields(peer.id = %call_state.peer, call.kind = "direct")
    )]
    async fn call_handshake(
        &self,
        send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
        recv: &mut FramedRead<RecvStream, LengthDelimitedCodec>,
        connection: &Connection,
        message_receiver: &mut Receiver<ProtocolMessage>,
        state: &Arc<SessionState>,
        call_state: EarlyCallState,
    ) -> Result<()> {
        // stop_io must always cancel, even when the call fails
        let stop_io = CancellationToken::new();
        let call_slot = &self.core_state.call_slot;
        let Some(expected_active) = call_slot.activate_direct_call(call_state.peer)? else {
            if state.stop_session.is_cancelled() {
                info!(
                    event = "call_handshake_slot_released_session_stopped",
                    peer.id = %call_state.peer
                );
                write_message(
                    send,
                    &ProtocolMessage::Goodbye {
                        reason: GoodbyeReason::SessionStopped,
                    },
                )
                .await?;
                return Err(ErrorKind::SessionStopped.into());
            }
            error!(
                event = "call_handshake_slot_transition_failed",
                peer.id = %call_state.peer
            );
            // Release only if this session is still the current map entry for the peer;
            // a collision-loser cleanup must not clobber the replacement session's slot.
            if is_session_still_current(&self.session_states, call_state.peer, state.id).await {
                call_slot.release_if_pending_for_peer(call_state.peer)?;
            }
            return Err(ErrorKind::CallAlreadyActive.into());
        };
        // show the overlay
        self.overlay.show();

        let result = self
            .call(
                &stop_io,
                call_state,
                &state.end_call,
                Some(OptionalCallArgs {
                    owner: expected_active,
                    connection,
                    control_send: send,
                    control_recv: recv,
                    message_receiver,
                    state,
                }),
            )
            .await;

        info!(event = "call_handshake_ended");
        // ensure that all background i/o threads are stopped
        stop_io.cancel();
        // the call has ended; release only against the snapshot captured before `call()` ran.
        let slot_released = call_slot.release_if_match(expected_active)?;
        if slot_released {
            // hide the overlay
            self.overlay.hide();
        }
        // Terminal `CallEnded` delivery happens AFTER authoritative teardown: by
        // this point I/O is joined and the call slot has been released (when this
        // session still owns it), so a stalled Dart callback cannot wedge backend
        // ownership. The session-stopped path stays silent (handled upstream as
        // `HandshakeDispatch::SessionStopped`); every other error path emits the
        // user-facing copy here.
        let terminal_payload = match result.as_ref() {
            Ok(Some((message, remote))) => Some((message.clone(), *remote)),
            Ok(None) => None,
            Err(error) if !error.is_session_stopped() => {
                let message = CallEndMessage::from_error(error);
                Some((message.into_string(), false))
            }
            Err(_) => None,
        };
        if let Some((message, remote)) = terminal_payload {
            self.callbacks
                .call_state(CallState::CallEnded(message, remote))
                .await;
        }
        // send a goodbye message on errors and notify the frontend so the caller
        // exits the connecting state. Session-stopped is intentionally silent
        // (handled as `HandshakeDispatch::SessionStopped` upstream).
        if let Err(error) = result.as_ref() {
            warn!(event = "call_handshake_sending_error_goodbye", ?error);
            let message = ProtocolMessage::error_goodbye(error);
            write_message(send, &message).await?;
        }

        result.map(|_| ())
    }

    /// Normal call & self-test logic
    #[instrument(
        name = "call.run",
        skip_all,
        fields(
            peer.id = %call_state.peer,
            codec.enabled = call_state.codec_config().0,
            sample_rate = call_state.remote_configuration.sample_rate
        )
    )]
    pub(crate) async fn call(
        &self,
        stop_io: &CancellationToken,
        call_state: EarlyCallState,
        end_call: &Arc<Notify>,
        optional: Option<OptionalCallArgs<'_>>,
    ) -> Result<Option<(String, bool)>> {
        // on ios the audio session must be configured
        #[cfg(target_os = "ios")]
        configure_audio_session();

        // shared statistics values
        let statistics_state = StatisticsCollectorState::new(optional.as_ref().map(|o| o.state));
        // reference for use in networking tasks
        let loss = statistics_state.loss.clone();

        // the two clients agree on these codec options
        let codec_config = call_state.codec_config();

        let (stream_error_sender, mut stream_error_receiver) = unbounded_channel();

        // Setup input (stream is managed internally)
        let mut input_helper = self
            .setup_input(
                codec_config,
                &statistics_state,
                end_call,
                stream_error_sender.clone(),
            )
            .await?;

        // Setup output (stream is managed internally)
        let mut output_helper = self
            .setup_output(
                call_state.peer,
                call_state.remote_configuration.sample_rate as f64,
                codec_config.0,
                &statistics_state,
                end_call.clone(),
                stream_error_sender,
            )
            .await?;

        let statistics_handle = spawn_task(statistics_collector(
            statistics_state,
            self.callbacks.statistics_callback(),
            stop_io.clone(),
            self.core_state.efficiency_mode.load(Relaxed),
            self.core_state.statistics_paused.clone(),
        ));

        let call_result = if let Some(o) = optional {
            let input_handle = spawn_task(audio_input(
                input_helper.receiver(),
                ConstConnection::new(o.connection.clone(), self.core_state.audio_sequence.clone()),
                stop_io.clone(),
            ));

            let output_handle = spawn_task(audio_output(
                output_helper.sender(),
                o.connection.clone(),
                stop_io.clone(),
                loss,
                call_state.remote_configuration.sample_rate,
            ));

            let video_state = Arc::clone(o.state);
            let controller_future =
                self.call_controller(o, call_state.peer, &mut stream_error_receiver);

            info!(event = "call_controller_starting");

            let call_ended = match controller_future.await {
                Ok(CallControllerOutcome::Notify { message, remote }) => {
                    info!(event = "call_controller_result", remote, message = %message);
                    Some((message, remote))
                }
                Err(error) => {
                    error!(event = "call_controller_error", error = %error);
                    let message = CallEndMessage::from_error(&error);
                    Some((message.into_string(), false))
                }
                _ => None,
            };

            video_state
                .video
                .stop_all(VideoTerminalReason::Teardown)
                .await;

            info!(event = "call_controller_done_notifying_stop_io");
            stop_io.cancel();

            match input_handle.await {
                Ok(Ok(())) => info!(event = "audio_input_joined"),
                Ok(Err(error)) => {
                    error!(event = "audio_input_failed", error = %error);
                }
                Err(error) => {
                    error!(event = "audio_input_join_failed", error = %error);
                }
            }

            match output_handle.await {
                Ok(Ok(())) => info!(event = "audio_output_joined"),
                Ok(Err(error)) => {
                    error!(event = "audio_output_failed", error = %error);
                }
                Err(error) => {
                    error!(event = "audio_output_join_failed", error = %error);
                }
            }

            info!(event = "call_controller_returned");
            Ok(call_ended)
        } else {
            let result = loopback(
                input_helper.receiver(),
                output_helper.sender(),
                stop_io,
                end_call,
                &mut stream_error_receiver,
            )
            .await;
            stop_io.cancel();
            result.map(|_| None)
        };

        debug!(event = "call_teardown_start");
        // on ios the audio session must be deactivated
        #[cfg(target_os = "ios")]
        deactivate_audio_session();
        // cleanup web input on WASM
        #[cfg(target_family = "wasm")]
        {
            *self.web_input.lock().await = None;
        }
        // join background tasks
        statistics_handle.await?;
        // dropping input and output handles cleans up resources
        debug!(event = "call_teardown_done");
        call_result
    }

    /// Controller for normal calls
    #[instrument(name = "call.controller", skip_all)]
    async fn call_controller(
        &self,
        o: OptionalCallArgs<'_>,
        peer: PublicKey,
        stream_errors: &mut UnboundedReceiver<AudioStreamError>,
    ) -> Result<CallControllerOutcome> {
        let identity = self.peer_id().await;
        let mut stream_errors_open = true;
        // Chat left in the session channel by an earlier call (sent just before it
        // ended) belongs to that call. Discard it before `CallVideo::new` opens this
        // call's registration, which is what admits new chat from `send_chat`.
        while o.message_receiver.try_recv().is_ok() {}
        let mut video = CallVideo::new(
            o.state,
            &self.core_state.screenshare_config,
            o.connection,
            o.owner,
        )
        .await;

        CONNECTED.store(true, Relaxed);
        // Race Connected delivery against the two authoritative teardown signals
        // so a parked frontend observation cannot keep the controller (and thus
        // `TelepathyHandle::end_call`) blocked indefinitely. If teardown wins,
        // emit the same best-effort goodbye the in-loop `end_call` branch does
        // and proceed to release the slot: a local hang-up ends silently, a
        // session teardown reports the end of the call.
        let call_slot = &self.core_state.call_slot;
        let connected_delivered = self
            .deliver_callback_against_teardown_with(
                o.state.end_call_requested(call_slot),
                &[&o.state.stop_session],
                self.callbacks.call_state(CallState::Connected),
            )
            .await;
        if !connected_delivered {
            info!(
                event = "call_controller_teardown_during_connected",
                peer.id = %peer
            );
            _ = write_message(o.control_send, &ProtocolMessage::goodbye()).await;
            o.state.expect_crossing_goodbye();
            return Ok(session_teardown_outcome(&self.session_states, peer, o.state).await);
        }

        loop {
            select! {
                biased;

                error = stream_errors.recv(), if stream_errors_open => {
                    if let Some(error) = error {
                        let message = CallEndMessage::from_stream_error(&error).into_string();
                        _ = write_message(
                            o.control_send,
                            &ProtocolMessage::Goodbye {
                                reason: error.remote_reason(),
                            },
                        )
                        .await;
                        o.state.expect_crossing_goodbye();
                        break Ok(CallControllerOutcome::Notify { message, remote: false });
                    }
                    stream_errors_open = false;
                }
                // ends the call
                _ = o.state.end_call_requested(call_slot) => {
                    write_message(o.control_send, &ProtocolMessage::goodbye()).await?;
                    o.state.expect_crossing_goodbye();
                    break Ok(CallControllerOutcome::Silent);
                },
                _ = o.state.stop_session.cancelled() => {
                    // The backend tore the session down under the call (`stop_session`,
                    // identity switch, manager restart or shutdown); the frontend did not
                    // ask for this, so it must still learn that the call is over.
                    info!(event = "call_controller_session_stopped", peer.id = %peer);
                    _ = write_message(o.control_send, &ProtocolMessage::goodbye()).await;
                    break Ok(session_teardown_outcome(&self.session_states, peer, o.state).await);
                }
                action = video.next_action() => {
                    if self.core_state.call_slot.snapshot()? == o.owner {
                        video.apply(action, peer, o.control_send).await?;
                    }
                }
                // receives and handles messages from the callee
                result = read_message(o.control_recv) => {
                    let message: ProtocolMessage = result?;

                    match message {
                        ProtocolMessage::Goodbye { reason } => {
                            debug!(event = "call_goodbye_received", ?reason);
                            let message = CallEndMessage::from_goodbye_reason(reason).into_string();
                            break Ok(CallControllerOutcome::Notify {
                                message,
                                remote: true,
                            });
                        },
                        ProtocolMessage::Chat { text, attachments } => {
                            self.callbacks.message_received(ChatMessage {
                                text,
                                receiver: identity,
                                timestamp: Local::now(),
                                attachments,
                            }).await;
                        }
                        ProtocolMessage::Video { envelope } => {
                            if let Some(reply) = video.receive(&envelope).await {
                                write_message(o.control_send, &ProtocolMessage::video(reply)).await?;
                            }
                        }
                        _ => error!(event = "call_controller_unexpected_message", ?message),
                    }
                },
                // sends messages to the callee
                result = o.message_receiver.recv() => {
                    if let Some(message) = result {
                        write_message(o.control_send, &message).await?;
                    } else {
                        // if the channel closes, the call has ended
                        info!(event = "call_message_channel_closed");
                        break Ok(CallControllerOutcome::Notify {
                            message: String::new(),
                            remote: true,
                        });
                    }
                },
            }
        }
    }

    /// Manages connection with one room peer
    #[instrument(
        name = "room.handshake",
        skip_all,
        fields(peer.id = %call_state.peer, call.kind = "room")
    )]
    async fn room_handshake(
        &self,
        send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
        recv: &mut FramedRead<RecvStream, LengthDelimitedCodec>,
        connection: &Connection,
        call_state: EarlyCallState,
        session: &Arc<SessionState>,
        expected_room_hash: u64,
    ) -> Result<()> {
        let peer_id = call_state.peer;
        let connection_id = connection.stable_id();
        let Some((sender, cancel)) = self
            .await_room_state_for_peer(&session.stop_session, &peer_id, expected_room_hash)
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
        let Some(room_generation) = self
            .active_room_generation_for_peer(&peer_id, expected_room_hash)
            .await
        else {
            self.abandon_room_handshake(send, session, &peer_id).await;
            return Ok(());
        };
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
        self.request_room_reconcile();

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
    /// These exits (room gone, Join not delivered, admission aborted or lost to
    /// teardown) must discard a latched `start_call` permit exactly like the
    /// admitted exit does: `join_room` notifies every member session, and the
    /// side that answered the room `Hello` instead of dialing still holds that
    /// permit. Left in place, `session_inner` consumes it after the room ends and
    /// dials the former room peer as a direct call, claiming the slot. The
    /// reconcile request re-dials any peer a live room still needs, since the
    /// discarded permit may belong to a newer generation.
    async fn abandon_room_handshake(
        &self,
        send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
        session: &SessionState,
        peer_id: &PublicKey,
    ) {
        _ = write_message(send, &ProtocolMessage::goodbye()).await;
        discard_stale_room_start_call(session, peer_id).await;
        self.request_room_reconcile();
    }

    /// The controller for rooms
    #[instrument(
        name = "room.controller",
        skip_all,
        fields(room.hash = field::Empty, room.generation = start.room_generation)
    )]
    pub(crate) async fn room_controller(
        &self,
        receiver: Receiver<RoomMessage>,
        stop_io: &CancellationToken,
        start: RoomControllerStart,
    ) -> RoomControllerOutcome {
        let RoomControllerStart {
            end_sessions,
            end_call,
            operation,
            room_owner,
            room_generation,
            ready_sender,
            publication_receiver,
        } = start;
        let mut receiver = PendingRoomJoinGuard::new(receiver);
        let room_hash = self.room_hash().await;
        Span::current().record("room.hash", field::debug(room_hash));
        if end_sessions.is_cancelled() || operation.is_cancelled() {
            drop(ready_sender);
            return self
                .cleanup_room_controller(
                    stop_io,
                    RoomControllerCleanup {
                        end_sessions,
                        room_owner,
                        room_generation,
                        input_handle: None,
                        connections: HashMap::new(),
                        statistics_handle: None,
                        terminal_error: None,
                        outcome: RoomControllerOutcome::Silent,
                    },
                )
                .await;
        }
        // on ios the audio session must be configured
        #[cfg(target_os = "ios")]
        configure_audio_session();

        // moves sockets to audio_input
        let connection_sender = SharedConnections::default();
        // shared statistics
        let statistics_state = StatisticsCollectorState::new(None);
        // tracks connection state for peers keyed by transport stable id
        let mut connections: HashMap<usize, RoomConnection<H::OutputStream>> = HashMap::new();
        let mut peer_connections: HashMap<PublicKey, usize> = HashMap::new();
        let (stream_error_sender, mut stream_error_receiver) = unbounded_channel();
        let mut stream_errors_open = true;
        let mut terminal_error = None;
        // Completion channel for per-peer output tasks. Each spawned
        // `audio_output` signals its `connection_id` here on return so the
        // controller can remove the entry promptly instead of leaving the
        // handle dormant in the map.
        let (output_completion_tx, mut output_completion_rx) =
            unbounded_channel::<(usize, Result<()>)>();
        // Input task completion channel. The spawned input wrapper reports its
        // outcome here; a dropped sender (task panic before send) surfaces as
        // `RecvError`, letting the controller react to panics as well as clean
        // returns without polling the `JoinHandle` directly.
        let (input_done_tx, mut input_done_rx) = oneshot::channel::<Result<()>>();

        let mut input_helper = match select! {
            _ = end_sessions.cancelled() => {
                drop(ready_sender);
                return self
                    .cleanup_room_controller(
                        stop_io,
                        RoomControllerCleanup {
                            end_sessions,
                            room_owner,
                            room_generation,
                            input_handle: None,
                            connections: HashMap::new(),
                            statistics_handle: None,
                            terminal_error: None,
                            outcome: RoomControllerOutcome::Silent,
                        },
                    )
                    .await;
            }
            _ = operation.cancelled() => {
                drop(ready_sender);
                return self
                    .cleanup_room_controller(
                        stop_io,
                        RoomControllerCleanup {
                            end_sessions,
                            room_owner,
                            room_generation,
                            input_handle: None,
                            connections: HashMap::new(),
                            statistics_handle: None,
                            terminal_error: None,
                            outcome: RoomControllerOutcome::Silent,
                        },
                    )
                    .await;
            }
            result = self.setup_input(
                (true, true, 5_f32), // hard coded room codec options
                &statistics_state,
                &end_call,
                stream_error_sender.clone(),
            ) => result,
        } {
            Ok(helper) => helper,
            Err(error) => {
                drop(ready_sender);
                // Terminal observation is delivered from the outer controller task
                // after `cleanup_room_controller` releases `room_state` and the
                // slot, so a stalled Dart callback cannot wedge backend ownership.
                let message = CallEndMessage::from_error(&error).into_string();
                return self
                    .cleanup_room_controller(
                        stop_io,
                        RoomControllerCleanup {
                            end_sessions,
                            room_owner,
                            room_generation,
                            input_handle: None,
                            connections: HashMap::new(),
                            statistics_handle: None,
                            terminal_error: Some(error),
                            outcome: RoomControllerOutcome::Notify { message },
                        },
                    )
                    .await;
            }
        };

        // An input callback can fail synchronously from `open_input`. Preserve
        // that error until RoomState publication has completed.
        let pending_stream_error = stream_error_receiver.try_recv().ok();
        if ready_sender.send(pending_stream_error.is_some()).is_err() {
            return self
                .cleanup_room_controller(
                    stop_io,
                    RoomControllerCleanup {
                        end_sessions,
                        room_owner,
                        room_generation,
                        input_handle: None,
                        connections: HashMap::new(),
                        statistics_handle: None,
                        terminal_error: None,
                        outcome: RoomControllerOutcome::Silent,
                    },
                )
                .await;
        }
        let publication_received = select! {
            _ = end_sessions.cancelled() => false,
            _ = operation.cancelled() => false,
            result = publication_receiver => result.is_ok(),
        };
        if !publication_received {
            return self
                .cleanup_room_controller(
                    stop_io,
                    RoomControllerCleanup {
                        end_sessions,
                        room_owner,
                        room_generation,
                        input_handle: None,
                        connections: HashMap::new(),
                        statistics_handle: None,
                        terminal_error: None,
                        outcome: RoomControllerOutcome::Silent,
                    },
                )
                .await;
        }

        if let Some(error) = pending_stream_error {
            let message = CallEndMessage::from_stream_error(&error).into_string();
            return self
                .cleanup_room_controller(
                    stop_io,
                    RoomControllerCleanup {
                        end_sessions,
                        room_owner,
                        room_generation,
                        input_handle: None,
                        connections: HashMap::new(),
                        statistics_handle: None,
                        terminal_error: Some(error.into_error_kind().into()),
                        outcome: RoomControllerOutcome::Notify { message },
                    },
                )
                .await;
        }

        // Keep the input handle in an `Option` so that any completion branch
        // which does not consume it (e.g. peer-local breaks, end_call, end_sessions)
        // can hand the still-running task to `cleanup_room_controller` for
        // bounded cancellation. The spawned wrapper reports its outcome via
        // `input_done_rx`; the `JoinHandle` itself still resolves to `Ok(())`
        // so centralized cleanup can timeout+abort a hung task.
        let input_connection_sender = connection_sender.clone();
        let input_audio_sequence = self.core_state.audio_sequence.clone();
        let input_stop_io = stop_io.clone();
        let input_receiver = input_helper.receiver();
        let mut input_handle: Option<JoinHandle<Result<()>>> = Some(spawn_task(async move {
            let result = audio_input(
                input_receiver,
                DynamicConnection::new(input_connection_sender, input_audio_sequence),
                input_stop_io,
            )
            .await;
            // Report completion to the controller loop. If the loop has already
            // moved on (receiver dropped during teardown), this send fails
            // silently; the JoinHandle still resolves for cleanup to classify.
            let _ = input_done_tx.send(result);
            Ok(())
        }));

        let statistics_handle = spawn_task(statistics_collector(
            statistics_state.clone(),
            self.callbacks.statistics_callback(),
            stop_io.clone(),
            self.core_state.efficiency_mode.load(Relaxed),
            self.core_state.statistics_paused.clone(),
        ));

        // kick the UI out of connecting mode
        if end_sessions.is_cancelled() || operation.is_cancelled() {
            return self
                .cleanup_room_controller(
                    stop_io,
                    RoomControllerCleanup {
                        end_sessions,
                        room_owner,
                        room_generation,
                        input_handle: input_handle.take(),
                        connections,
                        statistics_handle: Some(statistics_handle),
                        terminal_error: None,
                        outcome: RoomControllerOutcome::Silent,
                    },
                )
                .await;
        }
        // Frontend callback delivery must not block authoritative teardown.
        // If teardown is signaled while the Waiting observation is pending,
        // abandon it and proceed straight to clean up so the call slot and
        // room_state are released; otherwise the local hangup is consumed
        // here and the controller never exits.
        if !self
            .deliver_callback_against_teardown(
                &end_call,
                &[&end_sessions, &operation],
                self.callbacks.call_state(CallState::Waiting),
            )
            .await
        {
            return self
                .cleanup_room_controller(
                    stop_io,
                    RoomControllerCleanup {
                        end_sessions,
                        room_owner,
                        room_generation,
                        input_handle: input_handle.take(),
                        connections,
                        statistics_handle: Some(statistics_handle),
                        terminal_error: None,
                        outcome: RoomControllerOutcome::Silent,
                    },
                )
                .await;
        }
        let mut outcome = RoomControllerOutcome::Silent;

        loop {
            select! {
                biased;

                _ = end_sessions.cancelled() => {
                    break;
                }
                _ = operation.cancelled() => {
                    break;
                }
                error = stream_error_receiver.recv(), if stream_errors_open => {
                    if let Some(error) = error {
                        let message = CallEndMessage::from_stream_error(&error).into_string();
                        let remote_reason = error.remote_reason();
                        // Each installed handshake owns the framed control writer, so terminal
                        // commands preserve control-stream ordering without opening a new stream.
                        for (connection_id, room_connection) in connections.iter() {
                            if room_connection
                                .terminal_sender
                                .send(RoomControl::Goodbye(remote_reason))
                                .is_err()
                            {
                                warn!(
                                    event = "room_audio_error_goodbye_signal_failed",
                                    connection.id = connection_id
                                );
                            }
                        }
                        outcome = RoomControllerOutcome::Notify { message };
                        break;
                    }
                    stream_errors_open = false;
                }
                message = receiver.recv() => {
                    match message {
                        Some(RoomMessage::Join {
                            connection,
                            state,
                            session_id,
                            terminal_sender,
                            admission_sender,
                        }) => {
                            if let Some(session) = self.session_states.read().await.get(&state.peer) {
                                if session.id != session_id {
                                    warn!(event = "room_join_stale_session", peer.id = %state.peer);
                                    let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                    continue;
                                }
                            } else {
                                warn!(event = "room_join_missing_session", peer.id = %state.peer);
                                let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                continue;
                            }

                            let connection_id = connection.stable_id();
                            info!(
                                event = "room_join_received",
                                peer.id = %state.peer,
                                connection.id = connection_id,
                            );

                            if connections.contains_key(&connection_id) {
                                warn!(
                                    event = "room_duplicate_join_same_connection",
                                    peer.id = %state.peer,
                                    connection.id = connection_id
                                );
                                let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                continue;
                            }

                            let setup_output_result = select! {
                                result = self.setup_output(
                                    state.peer,
                                    state.remote_configuration.sample_rate as f64,
                                    true,
                                    &statistics_state,
                                    end_call.clone(),
                                    stream_error_sender.clone(),
                                ) => result,
                                _ = end_sessions.cancelled() => {
                                    info!(event = "room_setup_output_interrupted_end_sessions", peer.id = %state.peer);
                                    let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                    break;
                                }
                                _ = operation.cancelled() => {
                                    info!(event = "room_setup_output_interrupted_operation", peer.id = %state.peer);
                                    let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                    break;
                                }
                            };
                            let mut helper = match setup_output_result {
                                Ok(helper) => helper,
                                Err(error) => {
                                    let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                    let reason = GoodbyeReason::AudioDeviceError;
                                    if terminal_sender.send(RoomControl::Goodbye(reason)).is_err() {
                                        warn!(
                                            event = "room_audio_error_goodbye_signal_failed",
                                            connection.id = connection_id
                                        );
                                    }
                                    for (installed_connection_id, room_connection) in &connections {
                                        if room_connection
                                            .terminal_sender
                                            .send(RoomControl::Goodbye(reason))
                                            .is_err()
                                        {
                                            warn!(
                                                event = "room_audio_error_goodbye_signal_failed",
                                                connection.id = installed_connection_id
                                            );
                                        }
                                    }
                                    let message = CallEndMessage::from_error(&error).into_string();
                                    terminal_error = Some(error);
                                    outcome = RoomControllerOutcome::Notify { message };
                                    break;
                                }
                            };
                            if connections.is_empty() {
                                CONNECTED.store(true, Relaxed);
                                // Frontend callback delivery must not block authoritative
                                // teardown; abandon Connected and break to cleanup.
                                if !self
                                    .deliver_callback_against_teardown(
                                        &end_call,
                                        &[&end_sessions, &operation],
                                        self.callbacks.call_state(CallState::Connected),
                                    )
                                    .await
                                {
                                    let _ = admission_sender.send(RoomJoinAdmission::Aborted);
                                    break;
                                }
                            }
                            connection_sender.push(connection.clone());
                            // begin sending. The wrapper reports completion to
                            // `output_completion_rx` so the controller can
                            // retire the entry instead of leaving the handle
                            // dormant in the map. If the receiver was dropped
                            // (room tearing down), the send fails silently;
                            // the JoinHandle still resolves for cleanup.
                            let completion_tx = output_completion_tx.clone();
                            let output_sender = helper.sender();
                            let output_connection = connection.clone();
                            let output_stop_io = stop_io.child_token();
                            let output_cancel = output_stop_io.clone();
                            let output_loss = statistics_state.loss.clone();
                            let output_sample_rate = state.remote_configuration.sample_rate;
                            let handle = spawn_task(async move {
                                let result = audio_output(
                                    output_sender,
                                    output_connection,
                                    output_stop_io,
                                    output_loss,
                                    output_sample_rate,
                                )
                                .await;
                                let _ = completion_tx.send((connection_id, result));
                                Ok(())
                            });

                            connections.insert(
                                connection_id,
                                RoomConnection {
                                    connection,
                                    _output: helper,
                                    handle,
                                    cancel: output_cancel,
                                    terminal_sender,
                                },
                            );
                            let previous_connection_id = peer_connections.insert(state.peer, connection_id);
                            if admission_sender
                                .send(RoomJoinAdmission::Admitted)
                                .is_err()
                            {
                                if let Some(previous_connection_id) = previous_connection_id {
                                    peer_connections.insert(state.peer, previous_connection_id);
                                } else {
                                    peer_connections.remove(&state.peer);
                                }
                                if let Some(mut installed) = connections.remove(&connection_id) {
                                    connection_sender.remove(&installed.connection);
                                    installed.cancel.cancel();
                                    installed
                                        .connection
                                        .close(VarInt::from_u32(0), b"admission canceled");
                                    match join_room_task_bounded(
                                        &mut installed.handle,
                                        "room_output",
                                        "admission",
                                    )
                                    .await
                                    {
                                        RoomTaskOutcome::PeerLocal => {}
                                        RoomTaskOutcome::Terminal(error) => {
                                            terminal_error = Some(error);
                                            outcome = RoomControllerOutcome::generic_terminal();
                                            break;
                                        }
                                    }
                                }
                                continue;
                            }
                            if let Some(old_connection_id) = previous_connection_id
                                && old_connection_id != connection_id
                                && let Some(old_connection) = connections.remove(&old_connection_id)
                            {
                                info!(
                                    event = "room_duplicate_join_replacing_connection",
                                    peer.id = %state.peer,
                                    old.connection.id = old_connection_id,
                                    new.connection.id = connection_id
                                );
                                connection_sender.remove(&old_connection.connection);
                                old_connection.cancel.cancel();
                                old_connection
                                    .connection
                                    .close(VarInt::from_u32(0), b"replaced");
                                let mut old_handle = old_connection.handle;
                                match join_room_task_bounded(
                                    &mut old_handle,
                                    "room_output",
                                    "replacement",
                                )
                                .await
                                {
                                    RoomTaskOutcome::PeerLocal => {}
                                    RoomTaskOutcome::Terminal(error) => {
                                        terminal_error = Some(error);
                                        outcome = RoomControllerOutcome::generic_terminal();
                                        break;
                                    }
                                }
                            }
                            // Frontend callback delivery must not block authoritative
                            // teardown; abandon RoomJoin and break to cleanup.
                            if !self
                                .deliver_callback_against_teardown(
                                    &end_call,
                                    &[&end_sessions, &operation],
                                    self.callbacks
                                        .call_state(CallState::RoomJoin(state.peer.to_string())),
                                )
                                .await
                            {
                                break;
                            }
                        }
                        Some(RoomMessage::Leave {
                            peer,
                            connection_id,
                        }) => {
                            match peer_connections.get(&peer).copied() {
                                Some(active_connection_id)
                                    if active_connection_id == connection_id =>
                                {
                                    // Frontend callback delivery must not block authoritative
                                    // teardown; abandon RoomLeave and break to cleanup.
                                    if !self
                                        .deliver_callback_against_teardown(
                                            &end_call,
                                            &[&end_sessions, &operation],
                                            self.callbacks
                                                .call_state(CallState::RoomLeave(peer.to_string())),
                                        )
                                        .await
                                    {
                                        break;
                                    }
                                    peer_connections.remove(&peer);
                                    if let Some(connection) = connections.remove(&connection_id) {
                                        connection_sender.remove(&connection.connection);
                                        connection.cancel.cancel();
                                        let mut handle = connection.handle;
                                        match join_room_task_bounded(
                                            &mut handle,
                                            "room_output",
                                            "leave",
                                        )
                                        .await
                                        {
                                            RoomTaskOutcome::PeerLocal => {}
                                            RoomTaskOutcome::Terminal(error) => {
                                                terminal_error = Some(error);
                                                outcome = RoomControllerOutcome::generic_terminal();
                                                break;
                                            }
                                        }
                                        info!(
                                            event = "room_connection_cleaned_up",
                                            peer.id = %peer,
                                            connection.id = connection_id
                                        );
                                    }
                                }
                                Some(active_connection_id) => {
                                    warn!(
                                        event = "room_leave_stale_connection",
                                        peer.id = %peer,
                                        leave.connection.id = connection_id,
                                        active.connection.id = active_connection_id
                                    );
                                }
                                None => {
                                    warn!(
                                        event = "room_leave_without_connection",
                                        peer.id = %peer,
                                        connection.id = connection_id
                                    );
                                }
                            }
                        }
                        None => {
                            warn!(event = "room_controller_channel_closed_unexpectedly");
                            outcome = RoomControllerOutcome::generic_terminal();
                            break;
                        }
                    }
                }
                _ = end_call.notified() => {
                    info!(event = "room_call_ended_signal");
                    break;
                }
                completion = output_completion_rx.recv() => {
                    if let Some((connection_id, result)) = completion
                        && let Some(connection) = connections.remove(&connection_id)
                    {
                        connection_sender.remove(&connection.connection);
                        let mut handle = connection.handle;
                        match join_room_task_bounded(
                            &mut handle,
                            "room_output",
                            "completion",
                        )
                        .await
                        {
                            RoomTaskOutcome::PeerLocal => {
                                let classification = match &result {
                                    Ok(()) => "clean",
                                    Err(_) => "error",
                                };
                                info!(
                                    event = "room_output_completed",
                                    connection.id = connection_id,
                                    completion.classification = classification,
                                );
                            }
                            RoomTaskOutcome::Terminal(error) => {
                                terminal_error = Some(error);
                                outcome = RoomControllerOutcome::generic_terminal();
                                break;
                            }
                        }
                    }
                }
                result = &mut input_done_rx => {
                    // Input task reported completion (or panicked before
                    // sending, surfacing as `RecvError`). Take the handle so
                    // centralized cleanup does not double-await it.
                    input_handle = None;
                    match result {
                        Ok(Ok(())) => warn!(event = "room_input_stopped_unexpectedly"),
                        Ok(Err(error)) => {
                            warn!(event = "room_input_closed_unexpectedly", ?error);
                        }
                        Err(_) => warn!(event = "room_input_join_failed_unexpectedly"),
                    }
                    outcome = RoomControllerOutcome::generic_terminal();
                    break;
                }
            }
        }

        self.cleanup_room_controller(
            stop_io,
            RoomControllerCleanup {
                end_sessions,
                room_owner,
                room_generation,
                input_handle: input_handle.take(),
                connections,
                statistics_handle: Some(statistics_handle),
                terminal_error,
                outcome,
            },
        )
        .await
    }
}

impl<C, H> Clone for TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    fn clone(&self) -> Self {
        Self {
            host: self.host.clone(),
            core_state: self.core_state.clone(),
            room_state: Arc::clone(&self.room_state),
            room_reconcile: Arc::clone(&self.room_reconcile),
            pending_room_admission: self.pending_room_admission.clone(),
            pending_session_candidates: self.pending_session_candidates.clone(),
            pending_accept_transfers: self.pending_accept_transfers.clone(),
            accepted_answers: self.accepted_answers.clone(),
            in_flight_dials: self.in_flight_dials.clone(),
            outgoing_offers: self.outgoing_offers.clone(),
            withdrawn_offers: self.withdrawn_offers.clone(),
            session_states: Arc::clone(&self.session_states),
            start_session: self.start_session.clone(),
            cancel_outbound_connections: Arc::clone(&self.cancel_outbound_connections),
            outbound_attempts: Arc::clone(&self.outbound_attempts),
            session_availability: Arc::clone(&self.session_availability),
            overlay: self.overlay.clone(),
            #[cfg(target_family = "wasm")]
            web_input: Arc::clone(&self.web_input),
            callbacks: Arc::clone(&self.callbacks),
        }
    }
}

pub(crate) struct RoomConnection<O> {
    pub(crate) connection: Connection,
    _output: OutputHelper<O>,
    pub(crate) handle: JoinHandle<Result<()>>,
    cancel: CancellationToken,
    terminal_sender: UnboundedSender<RoomControl>,
}

pub(crate) struct RoomControllerStart {
    pub(crate) end_sessions: CancellationToken,
    pub(crate) end_call: Arc<Notify>,
    pub(crate) operation: CancellationToken,
    pub(crate) room_owner: CallSlotSnapshot,
    pub(crate) room_generation: u64,
    pub(crate) ready_sender: oneshot::Sender<bool>,
    pub(crate) publication_receiver: oneshot::Receiver<()>,
}

pub(crate) struct RoomControllerCleanup<O> {
    pub(crate) end_sessions: CancellationToken,
    pub(crate) room_owner: CallSlotSnapshot,
    pub(crate) room_generation: u64,
    pub(crate) input_handle: Option<JoinHandle<Result<()>>>,
    pub(crate) connections: HashMap<usize, RoomConnection<O>>,
    pub(crate) statistics_handle: Option<JoinHandle<()>>,
    pub(crate) terminal_error: Option<Error>,
    pub(crate) outcome: RoomControllerOutcome,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum RoomControllerOutcome {
    Silent,
    /// Terminal room observation. The `message` is delivered to the frontend
    /// from the outer controller task AFTER `cleanup_room_controller` has
    /// released `room_state` and the call slot, so a stalled Dart callback
    /// cannot wedge backend ownership.
    Notify {
        message: String,
    },
}

impl RoomControllerOutcome {
    fn generic_terminal() -> Self {
        Self::Notify {
            message: CALL_END_GENERIC.to_string(),
        }
    }

    pub(crate) fn into_message(self) -> Option<String> {
        match self {
            RoomControllerOutcome::Silent => None,
            RoomControllerOutcome::Notify { message } => Some(message),
        }
    }
}

enum CallControllerOutcome {
    Silent,
    Notify { message: String, remote: bool },
}

/// How a direct call ends when a teardown signal won over the controller. A call whose
/// session the backend removed (`stop_session`, `reset_sessions`) reports `CallEnded`: the
/// frontend did not ask for it. A local hang-up stays silent because the frontend
/// initiated it, and so does a session replaced by a collision winner, whose call the
/// caller re-drives on the replacement.
async fn session_teardown_outcome(
    session_states: &Arc<RwLock<HashMap<PublicKey, Arc<SessionState>>>>,
    peer: PublicKey,
    state: &SessionState,
) -> CallControllerOutcome {
    if state.stop_session.is_cancelled()
        && session_relation(session_states, peer, state.id).await != SessionRelation::Replaced
    {
        CallControllerOutcome::Notify {
            message: CallEndMessage::from_error(&ErrorKind::SessionStopped.into()).into_string(),
            remote: false,
        }
    } else {
        CallControllerOutcome::Silent
    }
}

pub(crate) struct OptionalCallArgs<'a> {
    owner: CallSlotSnapshot,
    connection: &'a Connection,
    control_send: &'a mut FramedWrite<SendStream, LengthDelimitedCodec>,
    control_recv: &'a mut FramedRead<RecvStream, LengthDelimitedCodec>,
    message_receiver: &'a mut Receiver<ProtocolMessage>,
    state: &'a Arc<SessionState>,
}

struct SessionTransport {
    send: FramedWrite<SendStream, LengthDelimitedCodec>,
    recv: FramedRead<RecvStream, LengthDelimitedCodec>,
    buffered_message: Option<ProtocolMessage>,
}

impl SessionTransport {
    fn new((send, recv): (SendStream, RecvStream)) -> Self {
        Self {
            send: LengthDelimitedCodec::builder()
                .max_frame_length(SESSION_MAX_FRAME_LENGTH)
                .length_field_type::<u64>()
                .new_write(send),
            recv: LengthDelimitedCodec::builder()
                .max_frame_length(SESSION_MAX_FRAME_LENGTH)
                .length_field_type::<u64>()
                .new_read(recv),
            buffered_message: None,
        }
    }
}

/// Shared session transport and control handles passed through negotiation and handshake.
pub(crate) struct SessionIo<'a> {
    pub(crate) send: &'a mut FramedWrite<SendStream, LengthDelimitedCodec>,
    pub(crate) recv: &'a mut FramedRead<RecvStream, LengthDelimitedCodec>,
    pub(crate) connection: &'a Connection,
    pub(crate) state: &'a Arc<SessionState>,
    pub(crate) message_channel: &'a mut (Sender<ProtocolMessage>, Receiver<ProtocolMessage>),
    pub(crate) keep_alive: &'a mut Interval,
    buffered_message: Option<ProtocolMessage>,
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

async fn read_session_message(
    buffered_message: &mut Option<ProtocolMessage>,
    recv: &mut FramedRead<RecvStream, LengthDelimitedCodec>,
) -> Result<ProtocolMessage> {
    if let Some(message) = buffered_message.take() {
        Ok(message)
    } else {
        read_message(recv).await
    }
}

/// Per-call inputs for [`TelepathyCore::negotiate_incoming_call`].
struct IncomingCallArgs<'a> {
    contact: &'a Contact,
    remote_audio_header: AudioHeader,
    /// Room hash advertised by the peer in their `Hello`; `Some` means they intend a room call.
    peer_room_hash: Option<u64>,
    other_ringtone: Option<Vec<u8>>,
    is_in_room: bool,
    /// Our current room hash from local state; compared against [`IncomingCallArgs::peer_room_hash`].
    local_room_hash: Option<u64>,
    /// The offer id from the peer's `Hello`.
    offer_id: u64,
}

/// Room-decision inputs to [`TelepathyCore::acquire_incoming_call_slot`].
///
/// Bundles the three values that decide whether the incoming `Hello` matches our
/// current room (room handshake) or a direct call. Kept separate from
/// [`IncomingCallArgs`] so the slot-acquisition signature stays compact.
struct IncomingRoomDecision {
    is_in_room: bool,
    peer_room_hash: Option<u64>,
    local_room_hash: Option<u64>,
}

#[derive(Clone, Default)]
struct PendingRoomAdmissionRegistry {
    inner: Arc<StdMutex<Option<PendingRoomAdmission>>>,
    /// The join that installed the current admission, kept apart from `inner` so it
    /// stays reachable by `end_call` and `shutdown` until it publishes `RoomState` or
    /// is dropped, even after a manager teardown took the admission out of `inner`.
    unpublished_join: Arc<StdMutex<Option<UnpublishedRoomJoin>>>,
}

struct PendingRoomAdmission {
    owner: CallSlotSnapshot,
    members: HashSet<PublicKey>,
    expected_room_hash: u64,
    completion: CancellationToken,
}

/// Tears down a join (and its controller) that holds the `RoomCall` slot but has not
/// published `RoomState`.
struct UnpublishedRoomJoin {
    owner: CallSlotSnapshot,
    cancel: CancellationToken,
}

#[derive(Clone)]
struct PendingRoomNegotiationSnapshot {
    expected_room_hash: u64,
    completion: CancellationToken,
}

fn lock_unpoisoned<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl PendingRoomAdmissionRegistry {
    fn install(
        &self,
        owner: CallSlotSnapshot,
        members: &[PublicKey],
        join_cancel: CancellationToken,
    ) -> PendingRoomAdmissionLease {
        let completion = CancellationToken::new();
        let expected_room_hash = room_hash_for_peers(members);
        let previous = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .replace(PendingRoomAdmission {
                owner,
                members: members.iter().copied().collect(),
                expected_room_hash,
                completion: completion.clone(),
            });
        if let Some(previous) = previous {
            previous.completion.cancel();
        }
        *lock_unpoisoned(&self.unpublished_join) = Some(UnpublishedRoomJoin {
            owner,
            cancel: join_cancel,
        });
        PendingRoomAdmissionLease {
            registry: self.clone(),
            owner,
            active: true,
        }
    }

    fn allows(&self, peer: &PublicKey, owner: CallSlotSnapshot) -> bool {
        owner.state == CallSlotState::RoomCall
            && self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_ref()
                .is_some_and(|pending| pending.owner == owner && pending.members.contains(peer))
    }

    fn negotiation_for(
        &self,
        peer: &PublicKey,
        owner: CallSlotSnapshot,
    ) -> Option<PendingRoomNegotiationSnapshot> {
        if owner.state != CallSlotState::RoomCall {
            return None;
        }
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .filter(|pending| pending.owner == owner && pending.members.contains(peer))
            .map(|pending| PendingRoomNegotiationSnapshot {
                expected_room_hash: pending.expected_room_hash,
                completion: pending.completion.clone(),
            })
    }

    fn finish_if_match(&self, owner: CallSlotSnapshot) {
        {
            let mut join = lock_unpoisoned(&self.unpublished_join);
            if join.as_ref().is_some_and(|join| join.owner == owner) {
                join.take();
            }
        }
        let pending = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.as_ref().is_some_and(|pending| pending.owner == owner) {
                guard.take()
            } else {
                None
            }
        };
        if let Some(pending) = pending {
            pending.completion.cancel();
        }
    }

    fn cancel_join_if_match(&self, owner: CallSlotSnapshot) -> bool {
        match lock_unpoisoned(&self.unpublished_join).as_ref() {
            Some(join) if join.owner == owner => {
                join.cancel.cancel();
                true
            }
            _ => false,
        }
    }

    fn cancel_join(&self) {
        if let Some(join) = lock_unpoisoned(&self.unpublished_join).as_ref() {
            join.cancel.cancel();
        }
    }

    fn cancel_current(&self) {
        let pending = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(pending) = pending {
            pending.completion.cancel();
        }
    }
}

pub(crate) struct PendingRoomAdmissionLease {
    registry: PendingRoomAdmissionRegistry,
    owner: CallSlotSnapshot,
    active: bool,
}

impl PendingRoomAdmissionLease {
    pub(crate) fn publish(mut self) {
        self.registry.finish_if_match(self.owner);
        self.active = false;
    }
}

impl Drop for PendingRoomAdmissionLease {
    fn drop(&mut self) {
        if self.active {
            self.registry.finish_if_match(self.owner);
        }
    }
}

/// Per-call inputs for [`TelepathyCore::negotiate_outgoing_call`].
struct OutgoingCallArgs<'a> {
    contact: &'a Contact,
    /// Our current room hash, sent to the peer in `Hello`; `Some` means a room call.
    room_hash: Option<u64>,
}

/// Result of routing a negotiated call into room or direct handshake.
enum HandshakeDispatch {
    Completed,
    SessionStopped,
}

/// Early slot-acquisition decision for an incoming `Hello`.
enum IncomingSlotDecision<'a> {
    /// Peer room hash matches ours; proceed without acquiring a direct-call slot.
    RoomMatch,
    /// Peer wants a room call but we are not in that room; `Reject` already sent.
    RejectedNotInRoom,
    /// Direct-call slot is busy; `Busy` already sent.
    Busy,
    /// Session is no longer the current map entry for the peer (collision-replacement
    /// loser or drained by `reset_sessions`); NO wire response is sent. The dialer is
    /// informed via connection teardown: a fresh replacement session (if any) owns
    /// its own connection and serves the dialer there; if no fresh session exists,
    /// the connection was closed in `acquire_incoming_call_slot` so the dialer
    /// observes a transport close rather than waiting for a `HelloAck` that will
    /// never come.
    StaleSession,
    Acquired(PendingDirectCallSlot<'a>),
}

pub(crate) enum OutgoingSlotDecision<'a> {
    Acquired(PendingDirectCallSlot<'a>),
    Busy,
    StaleSession,
    SessionStopped,
}

/// Result of handling one message while awaiting `HelloAck` on an outgoing call.
enum HelloResponse {
    Completed,
    SessionStopped,
    EndedWith(String),
    /// End the outgoing negotiation without notifying call ended (slot cleanup only).
    EndedSilently,
    /// Keep waiting (e.g. `KeepAlive`, ignored room reject/busy, simultaneous-dial winner).
    Continue,
}

/// Owns a direct-call pending slot from acquisition until handshake entry or explicit release.
///
/// Incoming negotiation takes over a matched incoming generation when its session is current;
/// an incoming match against pending outgoing remains owned by the simultaneous dial. Outgoing
/// negotiation may release either matched pending state through the exact captured generation.
/// The handshake path does not release the slot; it transitions the slot to active.
pub(crate) struct PendingDirectCallSlot<'a> {
    call_slot: &'a CallSlot,
    release_snapshot: Option<CallSlotSnapshot>,
    release_if_session_absent: bool,
}

impl<'a> PendingDirectCallSlot<'a> {
    /// Acquires or matches an incoming direct-call pending slot for `peer`.
    fn try_acquire_incoming(call_slot: &'a CallSlot, peer: PublicKey) -> Result<Option<Self>> {
        let (result, snapshot) =
            call_slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingIncoming, peer)?;
        match result {
            CallSlotAcquireResult::Acquired | CallSlotAcquireResult::MatchedPendingIncoming => {
                Ok(Some(Self {
                    call_slot,
                    release_snapshot: snapshot,
                    release_if_session_absent: true,
                }))
            }
            // In simultaneous dial, outgoing negotiation still owns the matching generation.
            CallSlotAcquireResult::MatchedPendingOutgoing => Ok(Some(Self {
                call_slot,
                release_snapshot: None,
                release_if_session_absent: false,
            })),
            CallSlotAcquireResult::Failed => Ok(None),
        }
    }

    /// Acquires or matches an outgoing direct-call pending slot for `peer`.
    pub(crate) fn try_acquire_outgoing(
        call_slot: &'a CallSlot,
        peer: PublicKey,
    ) -> Result<Option<Self>> {
        let (result, snapshot) =
            call_slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)?;
        match result {
            CallSlotAcquireResult::Acquired
            | CallSlotAcquireResult::MatchedPendingIncoming
            | CallSlotAcquireResult::MatchedPendingOutgoing => Ok(Some(Self {
                call_slot,
                release_snapshot: snapshot,
                release_if_session_absent: false,
            })),
            CallSlotAcquireResult::Failed => Ok(None),
        }
    }

    /// Releases the pending slot when negotiation fails before handshake.
    fn release(self) -> Result<()> {
        if let Some(snapshot) = self.release_snapshot {
            self.call_slot.release_if_match(snapshot)?;
        }
        Ok(())
    }
}

/// Outcome of [`TelepathyCore::negotiate_incoming_call`], mapped by [`TelepathyCore::session_inner`].
enum IncomingNegotiationOutcome {
    /// Handshake finished; session loop continues (`Ok(true)`).
    HandshakeComplete,
    /// Negotiation ended without handshake; session loop continues (`Ok(true)`).
    ContinueSession,
    /// Session was stopped during negotiation; exit session loop (`Ok(false)`).
    SessionStopped,
}

impl IncomingNegotiationOutcome {
    fn to_outcome(&self) -> bool {
        !matches!(self, Self::SessionStopped)
    }
}

/// Outcome of [`TelepathyCore::negotiate_outgoing_call`], mapped by [`TelepathyCore::session_inner`].
enum OutgoingNegotiationOutcome {
    /// Handshake finished; session loop continues (`Ok(true)`).
    HandshakeComplete,
    /// Call ended before handshake; session loop continues (`Ok(true)`).
    CallEnded,
    /// Session was stopped during negotiation; exit session loop (`Ok(false)`).
    SessionStopped,
}

impl OutgoingNegotiationOutcome {
    fn to_outcome(&self) -> bool {
        !matches!(self, Self::SessionStopped)
    }
}

fn abort_pending_room_joins(receiver: &mut Receiver<RoomMessage>) {
    while let Ok(message) = receiver.try_recv() {
        if let RoomMessage::Join {
            admission_sender, ..
        } = message
        {
            let _ = admission_sender.send(RoomJoinAdmission::Aborted);
        }
    }
}

struct PendingRoomJoinGuard(Receiver<RoomMessage>);

impl PendingRoomJoinGuard {
    fn new(receiver: Receiver<RoomMessage>) -> Self {
        Self(receiver)
    }
}

impl Drop for PendingRoomJoinGuard {
    fn drop(&mut self) {
        abort_pending_room_joins(&mut self.0);
    }
}

impl Deref for PendingRoomJoinGuard {
    type Target = Receiver<RoomMessage>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for PendingRoomJoinGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
#[derive(Default)]
struct RoomDialScheduler {
    dials: HashMap<PublicKey, RoomDialState>,
    rearms: HashMap<PublicKey, RoomRearmState>,
    next_attempt_id: u64,
}

struct RoomDialState {
    room_generation: u64,
    attempt_id: u64,
    retries: u32,
    next_attempt_at: Instant,
    in_flight: bool,
    has_session: bool,
    has_live_session: bool,
    cancel: CancellationToken,
}

struct RoomDialLaunch {
    peer: PublicKey,
    room_generation: u64,
    attempt_id: u64,
    cancel: CancellationToken,
}

struct RoomRearmState {
    room_generation: u64,
    attempts: u32,
    last_attempt_at: Instant,
}

struct RoomDialEvent {
    peer: PublicKey,
    room_generation: u64,
    attempt_id: u64,
}

enum ManagerDialEvent {
    Room(RoomDialEvent),
    DirectCompleted(PublicKey, u64),
}

#[derive(Default)]
struct SessionAvailability {
    peers: StdMutex<HashMap<PublicKey, PeerSessionAvailability>>,
    changed: Notify,
}

impl SessionAvailability {
    fn terminalize_all(&self) {
        let mut peers = self.peers.lock().unwrap();
        for state in peers.values_mut() {
            if state.active_attempt.take().is_some() {
                state.generation = state.generation.wrapping_add(1);
            }
        }
        drop(peers);
        self.changed.notify_waiters();
    }

    async fn wait_for_change(&self, peer: PublicKey, generation: u64) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self
                .peers
                .lock()
                .unwrap()
                .get(&peer)
                .map_or(0, |state| state.generation)
                > generation
            {
                return;
            }
            changed.await;
        }
    }

    fn complete_direct_attempt(&self, peer: PublicKey, attempt_id: u64) {
        let mut peers = self.peers.lock().unwrap();
        let Some(state) = peers.get_mut(&peer) else {
            return;
        };
        let Some(attempt) = state.active_attempt.as_mut() else {
            return;
        };
        if attempt.id != attempt_id {
            return;
        }
        attempt.direct_completed = true;
        if attempt.candidates == 0 {
            state.active_attempt = None;
            state.generation = state.generation.wrapping_add(1);
        }
        drop(peers);
        self.changed.notify_waiters();
    }
}

#[derive(Default)]
struct PeerSessionAvailability {
    next_attempt_id: u64,
    active_attempt: Option<DirectAttempt>,
    generation: u64,
}

struct DirectAttempt {
    id: u64,
    direct_completed: bool,
    candidates: usize,
}

const PENDING_OUTGOING_REPLACEMENT_GRACE: Duration = Duration::from_millis(500);
const PENDING_OUTGOING_REPLACEMENT_POLL: Duration = Duration::from_millis(10);

/// How long a session replaced by our own dial waits for the peer to acknowledge its
/// replacement goodbye. Dropping the connection discards data the peer has not read.
const REPLACEMENT_GOODBYE_DELIVERY_TIMEOUT: Duration = Duration::from_secs(1);

/// How long a call offer waits for the active call with the same peer on a replaced
/// session to end before answering Busy.
const SUPERSEDED_CALL_RELEASE_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a HelloAck is held for our own collision-winning dial to land or fail.
const WINNING_DIAL_WAIT: Duration = Duration::from_secs(5);

/// How long an outgoing room negotiation waits for an affirmative response after a
/// goodbye arrives mid-negotiation; covers teardown goodbyes from a previous room
/// generation crossing with an immediate rejoin.
const ROOM_GOODBYE_NEGOTIATION_GRACE: Duration = Duration::from_millis(500);

/// How long a parked accept prompt waits for adoption before expiring; matches the
/// caller's own offer window, after which no re-driven Hello can legitimately arrive.
const PARKED_ACCEPT_TRANSFER_TIMEOUT: Duration = HELLO_TIMEOUT;

/// Outcome of waiting for a pending outgoing call's replacement to materialize.
enum PendingOutgoingWait {
    /// a replacement session installed for the peer
    Replaced,
    /// a deferred collision candidate registered for this session; its resolution owns
    /// the pending call (re-drive on promote, terminalize on abort)
    CandidateRegistered,
    /// neither happened within the grace window
    Elapsed,
}

struct IncomingCandidateLease {
    availability: Arc<SessionAvailability>,
    peer: PublicKey,
    attempt_id: u64,
}

/// A pending accept prompt displaced when an outbound session-collision winner tore
/// down the session that owned the negotiation. The platform prompt stays open; the
/// replacement session's re-driven incoming negotiation adopts the handle.
struct PendingAcceptTransfer {
    id: Uuid,
    generation: Option<CallSlotSnapshot>,
    handle: JoinHandle<bool>,
    cancel: Arc<Notify>,
}

impl PendingAcceptTransfer {
    /// Cancels the prompt and releases the pending generation it retained.
    fn close(self, call_slot: &CallSlot) {
        if let Some(generation) = self.generation
            && let Err(error) = call_slot.release_if_match(generation)
        {
            warn!(event = "parked_accept_transfer_release_failed", ?error);
        }
        self.cancel.notify_one();
    }
}

#[derive(Clone, Default)]
struct PendingAcceptTransferRegistry {
    inner: Arc<StdMutex<HashMap<PublicKey, PendingAcceptTransfer>>>,
}

/// The user's accepted answer to one of a peer's call offers.
struct AcceptedAnswer {
    offer_id: u64,
    accepted_at: Instant,
}

#[derive(Clone, Default)]
struct AcceptedAnswerRegistry {
    inner: Arc<StdMutex<HashMap<PublicKey, AcceptedAnswer>>>,
}

impl AcceptedAnswerRegistry {
    /// Records that the user accepted `peer`'s offer `offer_id`.
    fn record(&self, peer: PublicKey, offer_id: u64) {
        self.inner.lock().unwrap().insert(
            peer,
            AcceptedAnswer {
                offer_id,
                accepted_at: Instant::now(),
            },
        );
    }

    /// Takes the answer for `peer` and reports whether it answers `offer_id`: the same
    /// offer re-driven after a collision replaced the session it was accepted on,
    /// within the caller's offer window. A different offer is a new call and prompts.
    fn take_matching(&self, peer: PublicKey, offer_id: u64) -> bool {
        let Some(answer) = self.inner.lock().unwrap().remove(&peer) else {
            return false;
        };
        answer.offer_id == offer_id && answer.accepted_at.elapsed() < PARKED_ACCEPT_TRANSFER_TIMEOUT
    }

    fn clear(&self) {
        self.inner.lock().unwrap().clear();
    }
}

/// The offer id of the pending outgoing direct call, keyed by its call-slot generation.
#[derive(Clone, Default)]
struct OutgoingOffers {
    current: Arc<StdMutex<Option<(u64, u64)>>>,
}

impl OutgoingOffers {
    /// Returns the offer id for the pending outgoing call with slot `generation`. A call
    /// re-driven on a collision replacement keeps its generation and so its offer id;
    /// a new call gets a fresh one.
    fn offer_for(&self, generation: Option<u64>) -> u64 {
        let mut current = self.current.lock().unwrap();
        if let (Some(generation), Some((held, offer_id))) = (generation, *current)
            && held == generation
        {
            return offer_id;
        }
        let offer_id = Uuid::new_v4().as_u64_pair().0;
        if let Some(generation) = generation {
            *current = Some((generation, offer_id));
        }
        offer_id
    }
}

/// When the user hung up on an outgoing offer, per peer.
#[derive(Clone, Default)]
struct WithdrawnOffers {
    inner: Arc<StdMutex<HashMap<PublicKey, Instant>>>,
}

impl WithdrawnOffers {
    fn record(&self, peer: PublicKey) {
        self.inner.lock().unwrap().insert(peer, Instant::now());
    }

    /// Takes the withdrawal for `peer` if one is still worth sending: after the
    /// offer window the peer's parked prompt has expired on its own.
    fn take(&self, peer: PublicKey) -> bool {
        self.inner
            .lock()
            .unwrap()
            .remove(&peer)
            .is_some_and(|withdrawn_at| withdrawn_at.elapsed() < PARKED_ACCEPT_TRANSFER_TIMEOUT)
    }

    fn clear(&self, peer: PublicKey) {
        self.inner.lock().unwrap().remove(&peer);
    }

    fn clear_all(&self) {
        self.inner.lock().unwrap().clear();
    }
}

/// Our outbound direct dials that are still connecting, per peer.
#[derive(Clone, Default)]
struct InFlightDials {
    inner: Arc<(StdMutex<HashMap<PublicKey, usize>>, Notify)>,
}

/// Marks one outbound dial as connecting until dropped.
struct InFlightDial {
    dials: InFlightDials,
    peer: PublicKey,
}

impl InFlightDials {
    fn begin(&self, peer: PublicKey) -> InFlightDial {
        *self.inner.0.lock().unwrap().entry(peer).or_default() += 1;
        InFlightDial {
            dials: self.clone(),
            peer,
        }
    }

    fn in_flight(&self, peer: PublicKey) -> bool {
        self.inner.0.lock().unwrap().contains_key(&peer)
    }

    async fn wait_landed(&self, peer: PublicKey) {
        loop {
            let changed = self.inner.1.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if !self.in_flight(peer) {
                return;
            }
            changed.await;
        }
    }
}

impl Drop for InFlightDial {
    fn drop(&mut self) {
        let mut dials = self.dials.inner.0.lock().unwrap();
        if let Some(count) = dials.get_mut(&self.peer) {
            *count -= 1;
            if *count == 0 {
                dials.remove(&self.peer);
            }
        }
        drop(dials);
        self.dials.inner.1.notify_waiters();
    }
}

/// Owns a pending accept prompt while the session waits on it. Dropping the guard (the
/// surrounding negotiation select cancelled) parks the prompt for adoption by the
/// replacement session when this session was displaced by an outbound collision winner;
/// otherwise the prompt is cancelled as before. `disarm` on a resolved prompt keeps the
/// drop a no-op so a stale answer is never parked.
struct AcceptPromptGuard {
    registry: PendingAcceptTransferRegistry,
    call_slot: CallSlot,
    state: Arc<SessionState>,
    peer: PublicKey,
    generation: Option<CallSlotSnapshot>,
    handle: Option<JoinHandle<bool>>,
    cancel: Option<Arc<Notify>>,
}

impl AcceptPromptGuard {
    fn new(
        registry: PendingAcceptTransferRegistry,
        call_slot: CallSlot,
        state: Arc<SessionState>,
        peer: PublicKey,
        generation: Option<CallSlotSnapshot>,
        handle: JoinHandle<bool>,
        cancel: Arc<Notify>,
    ) -> Self {
        Self {
            registry,
            call_slot,
            state,
            peer,
            generation,
            handle: Some(handle),
            cancel: Some(cancel),
        }
    }

    fn handle_mut(&mut self) -> &mut JoinHandle<bool> {
        self.handle
            .as_mut()
            .expect("accept prompt handle polled after disarm")
    }

    fn disarm(&mut self) {
        self.handle = None;
        self.cancel = None;
    }

    /// Parks the open prompt for adoption by the caller's replacement session,
    /// regardless of how this session ends.
    fn park_for_replacement(&mut self) {
        if let (Some(handle), Some(cancel)) = (self.handle.take(), self.cancel.take()) {
            self.registry
                .park(self.peer, self.generation, handle, cancel, &self.call_slot);
        }
    }
}

impl Drop for AcceptPromptGuard {
    fn drop(&mut self) {
        let (Some(handle), Some(cancel)) = (self.handle.take(), self.cancel.take()) else {
            return;
        };
        if self.state.was_replaced_by_outbound() {
            self.registry
                .park(self.peer, self.generation, handle, cancel, &self.call_slot);
        } else {
            cancel.notify_one();
        }
    }
}

impl PendingAcceptTransferRegistry {
    fn park(
        &self,
        peer: PublicKey,
        generation: Option<CallSlotSnapshot>,
        handle: JoinHandle<bool>,
        cancel: Arc<Notify>,
        call_slot: &CallSlot,
    ) {
        let id = Uuid::new_v4();
        let previous = self.inner.lock().unwrap().insert(
            peer,
            PendingAcceptTransfer {
                id,
                generation,
                handle,
                cancel,
            },
        );
        if let Some(previous) = previous {
            previous.cancel.notify_one();
        }
        // If no replacement session ever adopts the parked prompt (the caller hung up,
        // crashed, or its re-drive never arrives), the prompt and its retained pending
        // generation would leak: the prompt would stay open and the slot held forever.
        // Expire the transfer once the caller's own offer window has elapsed.
        let registry = self.clone();
        let call_slot = call_slot.clone();
        spawn_task(async move {
            sleep(PARKED_ACCEPT_TRANSFER_TIMEOUT).await;
            let expired = {
                let mut transfers = registry.inner.lock().unwrap();
                transfers
                    .get(&peer)
                    .is_some_and(|transfer| transfer.id == id)
                    .then(|| transfers.remove(&peer))
                    .flatten()
            };
            if let Some(expired) = expired {
                info!(event = "parked_accept_transfer_expired", peer.id = %peer);
                expired.close(&call_slot);
            }
        });
    }

    /// Closes the parked prompt for `peer` because the caller withdrew its offer,
    /// releasing the pending generation it retained. Returns whether one was parked.
    fn withdraw(&self, peer: PublicKey, call_slot: &CallSlot) -> bool {
        let Some(transfer) = self.inner.lock().unwrap().remove(&peer) else {
            return false;
        };
        transfer.close(call_slot);
        true
    }

    /// Takes the parked prompt for `peer` when the current slot still owns the same
    /// pending incoming generation; a stale transfer (slot released or re-acquired by
    /// a different call) is cancelled and not adopted.
    fn take_valid(
        &self,
        peer: PublicKey,
        current: Option<CallSlotSnapshot>,
    ) -> Option<PendingAcceptTransfer> {
        let transfer = self.inner.lock().unwrap().remove(&peer)?;
        let valid = match (&transfer.generation, current) {
            (Some(parked), Some(current)) => {
                current.state == CallSlotState::PendingIncoming
                    && current.direct_peer == Some(peer)
                    && current.generation == parked.generation
            }
            // the parked negotiation matched a simultaneous-dial outgoing generation;
            // adoption only makes sense while the slot is still pending for this peer
            (None, Some(current)) => {
                matches!(
                    current.state,
                    CallSlotState::PendingIncoming | CallSlotState::PendingOutgoing
                ) && current.direct_peer == Some(peer)
            }
            _ => false,
        };
        if valid {
            Some(transfer)
        } else {
            transfer.cancel.notify_one();
            None
        }
    }

    fn cancel_all(&self) {
        let transfers: Vec<_> = self.inner.lock().unwrap().drain().map(|(_, t)| t).collect();
        for transfer in transfers {
            transfer.cancel.notify_one();
        }
    }

    fn holds(&self, peer: PublicKey) -> bool {
        self.inner.lock().unwrap().contains_key(&peer)
    }
}

#[derive(Clone, Default)]
struct PendingSessionCandidateRegistry {
    inner: Arc<StdMutex<HashMap<PublicKey, PendingSessionCandidate>>>,
}

struct PendingSessionCandidate {
    id: Uuid,
    predecessor_id: Uuid,
    cancellation: CancellationToken,
    resolution: PendingSessionCandidateResolution,
}

#[derive(Clone)]
struct PendingSessionCandidateResolution {
    id: Uuid,
    completion: CancellationToken,
    promoted: Arc<AtomicBool>,
    terminal_pending: Arc<AtomicBool>,
}

enum PendingSessionCandidateResolutionOutcome {
    Final { aborted_with_terminal: bool },
    Superseded(PendingSessionCandidateResolution),
}

impl PendingSessionCandidateResolution {
    async fn completed(&self) {
        self.completion.cancelled().await;
    }

    fn aborted(&self) -> bool {
        self.completion.is_cancelled() && !self.promoted.load(Relaxed)
    }

    fn aborted_with_terminal(&self) -> bool {
        self.aborted() && self.terminal_pending.load(Relaxed)
    }
}

impl PendingSessionCandidateRegistry {
    fn try_install(
        &self,
        peer: PublicKey,
        predecessor_id: Uuid,
    ) -> Option<PendingSessionCandidateLease> {
        let mut candidates = self.inner.lock().unwrap();
        let terminal_pending = if let Some(candidate) = candidates.remove(&peer) {
            // The newest connection supersedes a parked candidate. A peer only dials
            // while it has no session of its own, so a fresh connection during parking
            // means the parked one belongs to a previous incarnation of that peer (for
            // example before a crash) and can never be used again. Cancelling the old
            // lease closes its connection; completing its resolution lets predecessor
            // waiters re-resolve against this replacement.
            candidate.cancellation.cancel();
            candidate.resolution.completion.cancel();
            candidate.predecessor_id == predecessor_id
                && candidate.resolution.terminal_pending.load(Relaxed)
        } else {
            false
        };
        let id = Uuid::new_v4();
        let cancellation = CancellationToken::new();
        let resolution = PendingSessionCandidateResolution {
            id,
            completion: CancellationToken::new(),
            promoted: Arc::new(AtomicBool::new(false)),
            terminal_pending: Arc::new(AtomicBool::new(terminal_pending)),
        };
        candidates.insert(
            peer,
            PendingSessionCandidate {
                id,
                predecessor_id,
                cancellation: cancellation.clone(),
                resolution: resolution.clone(),
            },
        );
        Some(PendingSessionCandidateLease {
            registry: self.clone(),
            peer,
            id,
            cancellation,
            resolution,
        })
    }

    fn resolution_for(
        &self,
        peer: PublicKey,
        predecessor_id: Uuid,
    ) -> Option<PendingSessionCandidateResolution> {
        self.inner.lock().unwrap().get(&peer).and_then(|candidate| {
            (candidate.predecessor_id == predecessor_id).then(|| candidate.resolution.clone())
        })
    }

    fn claim_terminal_resolution(
        &self,
        peer: PublicKey,
        predecessor_id: Uuid,
    ) -> Option<PendingSessionCandidateResolution> {
        let candidates = self.inner.lock().unwrap();
        let candidate = candidates.get(&peer)?;
        if candidate.predecessor_id != predecessor_id {
            return None;
        }
        candidate.resolution.terminal_pending.store(true, Relaxed);
        Some(candidate.resolution.clone())
    }

    fn resolve_completed(
        &self,
        peer: PublicKey,
        predecessor_id: Uuid,
        resolution_id: Uuid,
    ) -> PendingSessionCandidateResolutionOutcome {
        let mut candidates = self.inner.lock().unwrap();
        let Some(candidate) = candidates.get(&peer) else {
            return PendingSessionCandidateResolutionOutcome::Final {
                aborted_with_terminal: false,
            };
        };
        if candidate.id == resolution_id {
            let aborted_with_terminal = candidate.resolution.aborted_with_terminal();
            candidates.remove(&peer);
            PendingSessionCandidateResolutionOutcome::Final {
                aborted_with_terminal,
            }
        } else if candidate.predecessor_id == predecessor_id {
            PendingSessionCandidateResolutionOutcome::Superseded(candidate.resolution.clone())
        } else {
            PendingSessionCandidateResolutionOutcome::Final {
                aborted_with_terminal: false,
            }
        }
    }

    fn cancel_all(&self) {
        let candidates = self.inner.lock().unwrap();
        for candidate in candidates.values() {
            candidate.cancellation.cancel();
        }
    }
}

struct PendingSessionCandidateLease {
    registry: PendingSessionCandidateRegistry,
    peer: PublicKey,
    id: Uuid,
    cancellation: CancellationToken,
    resolution: PendingSessionCandidateResolution,
}

impl PendingSessionCandidateLease {
    async fn cancelled(&self) {
        self.cancellation.cancelled().await;
    }

    fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
    }

    fn promote(&self) {
        let mut candidates = self.registry.inner.lock().unwrap();
        if candidates
            .get(&self.peer)
            .is_some_and(|candidate| candidate.id == self.id)
        {
            self.resolution.promoted.store(true, Relaxed);
            self.resolution.completion.cancel();
            candidates.remove(&self.peer);
        }
    }
}

impl Drop for PendingSessionCandidateLease {
    fn drop(&mut self) {
        let mut candidates = self.registry.inner.lock().unwrap();
        if candidates
            .get(&self.peer)
            .is_some_and(|candidate| candidate.id == self.id)
        {
            if !self.resolution.terminal_pending.load(Relaxed) {
                candidates.remove(&self.peer);
            }
            self.resolution.completion.cancel();
        }
    }
}

impl Drop for IncomingCandidateLease {
    fn drop(&mut self) {
        let mut peers = self.availability.peers.lock().unwrap();
        let Some(state) = peers.get_mut(&self.peer) else {
            return;
        };
        let Some(attempt) = state.active_attempt.as_mut() else {
            return;
        };
        if attempt.id != self.attempt_id {
            return;
        }
        attempt.candidates = attempt.candidates.saturating_sub(1);
        if attempt.direct_completed && attempt.candidates == 0 {
            state.active_attempt = None;
            state.generation = state.generation.wrapping_add(1);
        }
        drop(peers);
        self.availability.changed.notify_waiters();
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SessionAvailabilitySnapshot {
    pub(crate) generation: u64,
    pub(crate) waiting_for_session: bool,
}

impl<C, H> TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(crate) fn begin_direct_attempt(&self, peer: PublicKey) -> u64 {
        let mut peers = self.session_availability.peers.lock().unwrap();
        let state = peers.entry(peer).or_default();
        if let Some(attempt) = &state.active_attempt {
            return attempt.id;
        }
        state.next_attempt_id = state.next_attempt_id.wrapping_add(1);
        let attempt_id = state.next_attempt_id;
        state.active_attempt = Some(DirectAttempt {
            id: attempt_id,
            direct_completed: false,
            candidates: 0,
        });
        state.generation = state.generation.wrapping_add(1);
        drop(peers);
        self.session_availability.changed.notify_waiters();
        attempt_id
    }

    pub(crate) fn clear_session_availability(&self) {
        self.session_availability.terminalize_all();
    }

    pub(crate) fn cancel_pending_session_candidates(&self) {
        self.pending_session_candidates.cancel_all();
        self.pending_accept_transfers.cancel_all();
        self.accepted_answers.clear();
        self.withdrawn_offers.clear_all();
    }

    /// Records that the user hung up on the pending outgoing call to `peer`.
    pub(crate) fn record_withdrawn_offer(&self, peer: PublicKey) {
        self.withdrawn_offers.record(peer);
    }

    pub(crate) fn complete_direct_attempt(&self, peer: PublicKey, attempt_id: u64) {
        self.session_availability
            .complete_direct_attempt(peer, attempt_id);
    }

    /// Whether our own dial to `peer` is still connecting and will replace the current
    /// session through the collision tiebreaker once it lands.
    async fn winning_dial_in_flight(&self, peer: PublicKey) -> bool {
        self.in_flight_dials.in_flight(peer)
            && should_keep_new_session(&self.peer_id().await, &peer, true)
    }

    /// Waits, bounded, for our in-flight dials to `peer` to land or fail.
    async fn wait_for_winning_dial(&self, peer: PublicKey) {
        _ = timeout(WINNING_DIAL_WAIT, self.in_flight_dials.wait_landed(peer)).await;
    }

    fn is_current_direct_attempt(&self, peer: PublicKey, attempt_id: u64) -> bool {
        self.session_availability
            .peers
            .lock()
            .unwrap()
            .get(&peer)
            .and_then(|state| state.active_attempt.as_ref())
            .is_some_and(|attempt| attempt.id == attempt_id)
    }

    fn handoff_incoming_candidate(&self, peer: PublicKey) -> Option<IncomingCandidateLease> {
        let mut peers = self.session_availability.peers.lock().unwrap();
        let state = peers.get_mut(&peer)?;
        let attempt = state.active_attempt.as_mut()?;
        let attempt_id = attempt.id;
        attempt.candidates += 1;
        state.generation = state.generation.wrapping_add(1);
        drop(peers);
        self.session_availability.changed.notify_waiters();
        Some(IncomingCandidateLease {
            availability: Arc::clone(&self.session_availability),
            peer,
            attempt_id,
        })
    }

    fn publish_session_locked(&self, peer: PublicKey) {
        let mut peers = self.session_availability.peers.lock().unwrap();
        let state = peers.entry(peer).or_default();
        state.generation = state.generation.wrapping_add(1);
        drop(peers);
        self.session_availability.changed.notify_waiters();
    }

    pub(crate) fn session_availability_snapshot(
        &self,
        peer: PublicKey,
    ) -> SessionAvailabilitySnapshot {
        let peers = self.session_availability.peers.lock().unwrap();
        let state = peers.get(&peer);
        SessionAvailabilitySnapshot {
            generation: state.map_or(0, |state| state.generation),
            waiting_for_session: state.is_some_and(|state| state.active_attempt.is_some()),
        }
    }

    pub(crate) async fn wait_for_session_availability_change(
        &self,
        peer: PublicKey,
        generation: u64,
    ) {
        self.session_availability
            .wait_for_change(peer, generation)
            .await;
    }

    /// Briefly waits for a collision replacement for `peer` to materialize while a
    /// pending outgoing call could still be re-driven. The candidate registry and the
    /// session map are ordered by different locks, so both are polled: an installed
    /// replacement (`Replaced`) and a freshly registered deferred candidate
    /// (`CandidateRegistered`) both stop the wait promptly.
    async fn wait_for_pending_outgoing_replacement(
        &self,
        peer: PublicKey,
        session_id: Uuid,
        deadline: Instant,
    ) -> PendingOutgoingWait {
        let mut poll = interval(PENDING_OUTGOING_REPLACEMENT_POLL);
        loop {
            poll.tick().await;
            let replaced = self
                .session_states
                .read()
                .await
                .get(&peer)
                .is_some_and(|session| session.id != session_id);
            if replaced {
                return PendingOutgoingWait::Replaced;
            }
            if self
                .pending_session_candidates
                .resolution_for(peer, session_id)
                .is_some()
            {
                return PendingOutgoingWait::CandidateRegistered;
            }
            if !matches!(
                self.core_state.call_slot.current(),
                CallSlotState::PendingOutgoing
            ) || Instant::now() >= deadline
            {
                return PendingOutgoingWait::Elapsed;
            }
        }
    }
}

impl RoomDialScheduler {
    fn reconcile(
        &mut self,
        desired: Option<(u64, HashSet<PublicKey>)>,
        admitted_sessions: &HashSet<PublicKey>,
        active_sessions: &HashSet<PublicKey>,
        now: Instant,
    ) {
        let Some((room_generation, desired_peers)) = desired else {
            self.cancel_all();
            return;
        };

        self.dials.retain(|peer, dial| {
            let keep = dial.room_generation == room_generation && desired_peers.contains(peer);
            if !keep {
                dial.cancel.cancel();
            }
            keep
        });
        self.rearms.retain(|peer, rearm| {
            rearm.room_generation == room_generation && desired_peers.contains(peer)
        });

        for (peer, dial) in &mut self.dials {
            let has_session = active_sessions.contains(peer);
            let has_live_session = admitted_sessions.contains(peer);
            if dial.has_session && !has_session && !dial.in_flight && dial.retries == 0 {
                dial.retries = 1;
                dial.next_attempt_at = now + ROOM_DIAL_EXISTING_SESSION_BACKOFF;
            }
            if has_live_session {
                dial.in_flight = false;
            }
            dial.has_session = has_session;
            dial.has_live_session = has_live_session;
        }

        for peer in desired_peers {
            if self.dials.contains_key(&peer) {
                continue;
            }
            self.next_attempt_id = self.next_attempt_id.wrapping_add(1);
            let has_session = active_sessions.contains(&peer);
            let has_live_session = admitted_sessions.contains(&peer);
            self.dials.insert(
                peer,
                RoomDialState {
                    room_generation,
                    attempt_id: self.next_attempt_id,
                    retries: 0,
                    next_attempt_at: now,
                    in_flight: false,
                    has_session,
                    has_live_session,
                    cancel: CancellationToken::new(),
                },
            );
        }
    }

    fn take_ready(
        &mut self,
        now: Instant,
        direct_dials: &HashSet<PublicKey>,
    ) -> Vec<RoomDialLaunch> {
        let available = ROOM_DIAL_CONCURRENCY.saturating_sub(
            self.dials
                .values()
                .filter(|dial| dial.in_flight && !dial.has_session && !dial.has_live_session)
                .count(),
        );
        if available == 0 {
            return Vec::new();
        }

        self.dials
            .iter_mut()
            .filter(|(_, dial)| {
                !dial.in_flight
                    && !dial.has_session
                    && !dial.has_live_session
                    && dial.retries < ROOM_DIAL_MAX_RETRIES
                    && dial.next_attempt_at <= now
            })
            .filter(|(peer, _)| !direct_dials.contains(*peer))
            .take(available)
            .map(|(peer, dial)| {
                dial.in_flight = true;
                RoomDialLaunch {
                    peer: *peer,
                    room_generation: dial.room_generation,
                    attempt_id: dial.attempt_id,
                    cancel: dial.cancel.clone(),
                }
            })
            .collect()
    }

    fn complete(&mut self, event: RoomDialEvent, now: Instant) {
        let Some(dial) = self.dials.get_mut(&event.peer) else {
            return;
        };
        if dial.room_generation != event.room_generation || dial.attempt_id != event.attempt_id {
            return;
        }

        dial.in_flight = false;
        dial.retries = dial.retries.saturating_add(1);
        dial.next_attempt_at = now + room_dial_backoff(dial.retries);
    }

    fn is_in_flight(&self, peer: PublicKey) -> bool {
        self.dials.get(&peer).is_some_and(|dial| dial.in_flight)
    }

    /// gates session re-arm notifications for a retained, non-admitted member:
    /// allowed immediately the first time per room generation, then throttled by
    /// the room dial backoff curve so a departed member is not re-negotiated
    /// on every reconcile tick
    fn rearm(&mut self, peer: PublicKey, room_generation: u64, now: Instant) -> bool {
        let attempts = match self.rearms.get(&peer) {
            Some(rearm) if rearm.room_generation == room_generation => {
                if now < rearm.last_attempt_at + room_dial_backoff(rearm.attempts) {
                    return false;
                }
                rearm.attempts.saturating_add(1)
            }
            _ => 1,
        };
        self.rearms.insert(
            peer,
            RoomRearmState {
                room_generation,
                attempts,
                last_attempt_at: now,
            },
        );
        true
    }

    fn cancel_all(&mut self) {
        for dial in self.dials.values() {
            dial.cancel.cancel();
        }
        self.dials.clear();
        self.rearms.clear();
    }
}

fn room_dial_backoff(retries: u32) -> Duration {
    // 100ms * 2^9 = 51.2s, so the shift limit lets the curve reach the 30s cap
    let multiplier = 1_u64 << retries.saturating_sub(1).min(9);
    Duration::from_millis(
        ROOM_DIAL_BACKOFF_BASE_MS
            .saturating_mul(multiplier)
            .min(ROOM_DIAL_BACKOFF_MAX_MS),
    )
}

enum ManagerIterationOutcome {
    Continue,
    Shutdown,
}

/// Bounded exponential backoff before restarting the session manager.
/// Retry `n` waits `BASE * 2^(n-1)` milliseconds, capped at [`MANAGER_RETRY_MAX_MS`].
fn manager_retry_delay_ms(retries: u32) -> u64 {
    if retries == 0 {
        return 0;
    }
    let exponent = retries.saturating_sub(1).min(63);
    let multiplier = 1u64.checked_shl(exponent).unwrap_or(u64::MAX);
    MANAGER_RETRY_BASE_MS
        .saturating_mul(multiplier)
        .min(MANAGER_RETRY_MAX_MS)
}

/// Tiebreaker for simultaneous-dial collision resolution.
///
/// When both peers send `Hello` before receiving the other's, the lower [`PublicKey`] yields
/// and accepts the incoming `Hello` (see `simultaneous_dial_detected_yielding` in
/// [`TelepathyCore::negotiate_outgoing_call`]); the higher peer keeps waiting for `HelloAck`.
fn should_keep_new_session(local_peer: &PublicKey, peer: &PublicKey, new_is_client: bool) -> bool {
    new_is_client == (local_peer < peer)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionRelation {
    Current,
    Absent,
    Replaced,
}

fn relation_in(
    states: &HashMap<PublicKey, Arc<SessionState>>,
    peer: PublicKey,
    session_id: Uuid,
) -> SessionRelation {
    match states.get(&peer) {
        Some(session) if session.id == session_id => SessionRelation::Current,
        Some(_) => SessionRelation::Replaced,
        None => SessionRelation::Absent,
    }
}

async fn session_relation(
    session_states: &Arc<RwLock<HashMap<PublicKey, Arc<SessionState>>>>,
    peer: PublicKey,
    session_id: Uuid,
) -> SessionRelation {
    let states = session_states.read().await;
    relation_in(&states, peer, session_id)
}

async fn is_session_still_current(
    session_states: &Arc<RwLock<HashMap<PublicKey, Arc<SessionState>>>>,
    peer: PublicKey,
    session_id: Uuid,
) -> bool {
    session_relation(session_states, peer, session_id).await == SessionRelation::Current
}

/// Releases only the exact pending generation captured by this negotiation. Incoming acquisition
/// remains releasable after session-map removal, but any replacement map entry owns matching state.
/// Matched outgoing state remains releasable only while its session is current.
async fn release_pending(
    session_states: &Arc<RwLock<HashMap<PublicKey, Arc<SessionState>>>>,
    peer: PublicKey,
    session_id: Uuid,
    pending_slot: &mut Option<PendingDirectCallSlot<'_>>,
) -> Result<()> {
    let Some(slot) = pending_slot.as_ref() else {
        return Ok(());
    };
    // Keep the read lock through synchronous release. Replacement installation takes the write
    // lock and retains matched generations, so dropping this guard first would let stale cleanup
    // release ownership after replacement became current.
    let states = session_states.read().await;
    let release = match relation_in(&states, peer, session_id) {
        SessionRelation::Current => true,
        SessionRelation::Absent => slot.release_if_session_absent,
        SessionRelation::Replaced => false,
    };
    if !release {
        return Ok(());
    }

    if let Some(slot) = pending_slot.take() {
        slot.release()?;
    }
    Ok(())
}

/// The goodbye a session sends its peer when stopped mid-negotiation. A session replaced
/// by our own collision-winning dial says so: the peer's offer continues on the
/// replacement, which is already established on this side.
fn session_stopped_goodbye(state: &SessionState) -> ProtocolMessage {
    let reason = if state.was_replaced_by_outbound() {
        GoodbyeReason::SessionReplaced
    } else {
        GoodbyeReason::SessionStopped
    };
    ProtocolMessage::Goodbye { reason }
}

/// Sends the goodbye for a session stopped mid-negotiation. A session replaced by our own
/// dial drops its connection right after, and closing a connection discards stream data
/// the peer has not read, so the replacement goodbye finishes the stream and waits
/// (bounded) for the peer to acknowledge it.
async fn send_session_stopped_goodbye(
    send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
    state: &SessionState,
) {
    if write_message(send, &session_stopped_goodbye(state))
        .await
        .is_err()
        || !state.was_replaced_by_outbound()
    {
        return;
    }
    if send.get_mut().finish().is_ok() {
        _ = timeout(
            REPLACEMENT_GOODBYE_DELIVERY_TIMEOUT,
            send.get_ref().stopped(),
        )
        .await;
    }
}

/// Sends a session-stopped `Goodbye` and releases this negotiation's pending generation.
async fn abort_negotiation_session_stopped(
    session_states: &Arc<RwLock<HashMap<PublicKey, Arc<SessionState>>>>,
    peer: PublicKey,
    state: &SessionState,
    send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
    pending_slot: &mut Option<PendingDirectCallSlot<'_>>,
) -> Result<()> {
    send_session_stopped_goodbye(send, state).await;
    release_pending(session_states, peer, state.id, pending_slot).await?;
    Ok(())
}

fn ringtone_is_within_limit(ringtone: &Option<Vec<u8>>) -> bool {
    ringtone
        .as_ref()
        .is_none_or(|ringtone| ringtone.len() <= MAX_RINGTONE_LENGTH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::messages::AudioHeader;
    use iroh::SecretKey;
    use speedy::{Readable, Writable};

    #[test]
    fn oversized_hello_ringtone_is_rejected_before_prompting() {
        let message = ProtocolMessage::Hello {
            ringtone: Some(vec![0; MAX_RINGTONE_LENGTH + 1]),
            audio_header: AudioHeader {
                sample_rate: 48_000,
                codec_enabled: true,
                vbr: false,
                residual_bits: 4.0,
            },
            room_hash: None,
            offer_id: 0x5f3a_9c1e_d2b4_8e07,
        };
        let encoded = message.write_to_vec().unwrap();
        let ProtocolMessage::Hello { ringtone, .. } =
            ProtocolMessage::read_from_buffer(&encoded).unwrap()
        else {
            panic!("expected Hello message");
        };

        assert!(!ringtone_is_within_limit(&ringtone));
    }

    /// A manager teardown takes the pending admission out of the registry
    /// (`cancel_current`). That must not hide the unpublished join from `end_call` and
    /// `shutdown`: in CI the teardown ran between `shutdown`'s `stop_manager` cancel and
    /// its sweep, the sweep found nothing, and the join published a room after
    /// shutdown began (room_controller-3 follow-up).
    #[test]
    fn unpublished_join_stays_cancellable_after_manager_teardown_takes_admission() {
        let registry = PendingRoomAdmissionRegistry::default();
        let owner = CallSlotSnapshot {
            state: CallSlotState::RoomCall,
            direct_peer: None,
            generation: 7,
        };
        let members = [
            SecretKey::generate().public(),
            SecretKey::generate().public(),
        ];

        // shutdown's sweep after the teardown
        let join_cancel = CancellationToken::new();
        let lease = registry.install(owner, &members, join_cancel.clone());
        registry.cancel_current();
        assert!(
            !registry.allows(&members[0], owner),
            "teardown revokes the admission"
        );
        registry.cancel_join();
        assert!(
            join_cancel.is_cancelled(),
            "shutdown must still reach the unpublished join"
        );
        drop(lease);

        // end_call after the teardown, only for the join that owns the slot
        let join_cancel = CancellationToken::new();
        let lease = registry.install(owner, &members, join_cancel.clone());
        registry.cancel_current();
        let stale_owner = CallSlotSnapshot {
            generation: owner.generation - 1,
            ..owner
        };
        assert!(!registry.cancel_join_if_match(stale_owner));
        assert!(!join_cancel.is_cancelled());
        assert!(registry.cancel_join_if_match(owner));
        assert!(join_cancel.is_cancelled());
        drop(lease);

        // once published, the join is reached through RoomState instead
        let join_cancel = CancellationToken::new();
        let lease = registry.install(owner, &members, join_cancel.clone());
        lease.publish();
        registry.cancel_join();
        assert!(!registry.cancel_join_if_match(owner));
        assert!(
            !join_cancel.is_cancelled(),
            "a published join is not cancelled by the sweep"
        );

        // a dropped join leaves nothing behind
        let join_cancel = CancellationToken::new();
        drop(registry.install(owner, &members, join_cancel.clone()));
        assert!(!registry.cancel_join_if_match(owner));
        assert!(!join_cancel.is_cancelled());
    }
    use super::{
        MANAGER_RETRY_BASE_MS, MANAGER_RETRY_MAX_MS, manager_retry_delay_ms,
        should_keep_new_session,
    };

    #[test]
    fn manager_retry_delay_schedule_is_bounded_exponential_backoff() {
        assert_eq!(manager_retry_delay_ms(0), 0);
        assert_eq!(manager_retry_delay_ms(1), MANAGER_RETRY_BASE_MS);
        assert_eq!(manager_retry_delay_ms(2), MANAGER_RETRY_BASE_MS * 2);
        assert_eq!(manager_retry_delay_ms(3), MANAGER_RETRY_BASE_MS * 4);
        assert_eq!(manager_retry_delay_ms(4), MANAGER_RETRY_BASE_MS * 8);
        assert_eq!(manager_retry_delay_ms(6), MANAGER_RETRY_BASE_MS * 32);
        assert_eq!(manager_retry_delay_ms(7), MANAGER_RETRY_MAX_MS);
        assert_eq!(manager_retry_delay_ms(8), MANAGER_RETRY_MAX_MS);
        assert_eq!(manager_retry_delay_ms(u32::MAX), MANAGER_RETRY_MAX_MS);
    }

    #[test]
    fn session_collision_lower_peer_keeps_client_connection() {
        let first = SecretKey::generate().public();
        let second = SecretKey::generate().public();
        let (lower, higher) = if first < second {
            (first, second)
        } else {
            (second, first)
        };

        assert!(should_keep_new_session(&lower, &higher, true));
        assert!(!should_keep_new_session(&lower, &higher, false));
    }

    #[test]
    fn session_collision_higher_peer_keeps_server_connection() {
        let first = SecretKey::generate().public();
        let second = SecretKey::generate().public();
        let (lower, higher) = if first < second {
            (first, second)
        } else {
            (second, first)
        };

        assert!(!should_keep_new_session(&higher, &lower, true));
        assert!(should_keep_new_session(&higher, &lower, false));
    }

    #[test]
    fn incoming_candidate_leases_keep_the_direct_attempt_live_until_all_are_released() {
        let availability = Arc::new(SessionAvailability::default());
        let peer = SecretKey::generate().public();
        availability.peers.lock().unwrap().insert(
            peer,
            PeerSessionAvailability {
                next_attempt_id: 4,
                active_attempt: Some(DirectAttempt {
                    id: 4,
                    direct_completed: true,
                    candidates: 2,
                }),
                generation: 9,
            },
        );
        let first = IncomingCandidateLease {
            availability: Arc::clone(&availability),
            peer,
            attempt_id: 4,
        };
        let second = IncomingCandidateLease {
            availability: Arc::clone(&availability),
            peer,
            attempt_id: 4,
        };

        drop(first);
        let state = availability.peers.lock().unwrap();
        let attempt = state
            .get(&peer)
            .and_then(|state| state.active_attempt.as_ref())
            .expect("one candidate lease must preserve the completed direct attempt");
        assert_eq!(attempt.candidates, 1);
        drop(state);

        drop(second);
        let state = availability.peers.lock().unwrap();
        assert!(
            state
                .get(&peer)
                .expect("peer generation must remain after terminalization")
                .active_attempt
                .is_none(),
            "the final candidate lease must terminalize the completed direct attempt"
        );
        assert_eq!(state.get(&peer).unwrap().generation, 10);
    }

    #[test]
    fn availability_reset_terminalizes_without_reusing_peer_generation() {
        let availability = SessionAvailability::default();
        let peer = SecretKey::generate().public();
        availability.peers.lock().unwrap().insert(
            peer,
            PeerSessionAvailability {
                next_attempt_id: 7,
                active_attempt: Some(DirectAttempt {
                    id: 7,
                    direct_completed: false,
                    candidates: 0,
                }),
                generation: 12,
            },
        );

        availability.terminalize_all();
        let state = availability.peers.lock().unwrap();
        let peer_state = state
            .get(&peer)
            .expect("reset must retain peer generation state");
        assert!(peer_state.active_attempt.is_none());
        assert_eq!(peer_state.generation, 13);
        assert_eq!(peer_state.next_attempt_id, 7);
    }

    #[tokio::test]
    async fn availability_reset_wakes_an_armed_waiter() {
        let availability = SessionAvailability::default();
        let peer = SecretKey::generate().public();
        availability.peers.lock().unwrap().insert(
            peer,
            PeerSessionAvailability {
                next_attempt_id: 1,
                active_attempt: Some(DirectAttempt {
                    id: 1,
                    direct_completed: false,
                    candidates: 0,
                }),
                generation: 4,
            },
        );
        let wait = availability.wait_for_change(peer, 4);
        tokio::pin!(wait);
        let first_poll =
            std::future::poll_fn(|context| std::task::Poll::Ready(wait.as_mut().poll(context)))
                .await;
        assert!(matches!(first_poll, std::task::Poll::Pending));

        availability.terminalize_all();
        wait.await;
        let state = availability.peers.lock().unwrap();
        assert!(state.get(&peer).unwrap().active_attempt.is_none());
        assert_eq!(state.get(&peer).unwrap().generation, 5);
    }

    #[tokio::test]
    async fn pending_session_candidates_are_bounded_and_cancel_to_completion() {
        let registry = PendingSessionCandidateRegistry::default();
        let peer = SecretKey::generate().public();
        let predecessor_id = Uuid::new_v4();
        let first = registry
            .try_install(peer, predecessor_id)
            .expect("the first candidate should claim the peer");
        let first_resolution = registry
            .resolution_for(peer, predecessor_id)
            .expect("the predecessor should observe the first candidate");
        let second = registry
            .try_install(peer, predecessor_id)
            .expect("a newer connection should supersede the parked candidate");
        assert!(
            first.is_cancelled(),
            "the superseded candidate must be cancelled so its connection closes"
        );
        first_resolution.completed().await;
        let PendingSessionCandidateResolutionOutcome::Superseded(current) =
            registry.resolve_completed(peer, predecessor_id, first_resolution.id)
        else {
            panic!("predecessor waiters must follow the replacement candidate");
        };
        drop(first);
        assert_eq!(
            registry
                .resolution_for(peer, predecessor_id)
                .map(|resolution| resolution.id),
            Some(current.id),
            "dropping the superseded lease must keep the replacement registered"
        );
        let completion = registry
            .resolution_for(peer, predecessor_id)
            .expect("the predecessor should observe candidate completion");

        registry.cancel_all();
        assert!(
            second.is_cancelled(),
            "reset must cancel the retained candidate"
        );
        drop(second);
        completion.completed().await;

        assert!(
            registry.try_install(peer, predecessor_id).is_some(),
            "candidate ownership must be reusable after cancellation completes"
        );
    }

    #[tokio::test]
    async fn canceled_pending_candidate_registry_entry_survives_lease_completion() {
        let registry = PendingSessionCandidateRegistry::default();
        let peer = SecretKey::generate().public();
        let predecessor_id = Uuid::new_v4();
        let lease = registry
            .try_install(peer, predecessor_id)
            .expect("the candidate should claim the peer");
        let resolution = registry
            .resolution_for(peer, predecessor_id)
            .expect("the predecessor should observe candidate completion");

        registry.cancel_all();
        assert!(
            lease.is_cancelled(),
            "reset must cancel the retained candidate"
        );
        drop(lease);
        resolution.completed().await;

        assert!(
            registry.resolution_for(peer, predecessor_id).is_none(),
            "lease completion must remove the canceled candidate registry entry"
        );
    }

    #[tokio::test]
    async fn terminal_resolution_survives_sequential_aborted_candidates() {
        let registry = PendingSessionCandidateRegistry::default();
        let peer = SecretKey::generate().public();
        let predecessor_id = Uuid::new_v4();
        let first = registry
            .try_install(peer, predecessor_id)
            .expect("the first candidate should claim the peer");
        let first_resolution = registry
            .claim_terminal_resolution(peer, predecessor_id)
            .expect("the predecessor should defer its terminal outcome");

        drop(first);
        first_resolution.completed().await;

        let second = registry
            .try_install(peer, predecessor_id)
            .expect("an aborted candidate should be replaceable");
        let second_resolution = registry
            .resolution_for(peer, predecessor_id)
            .expect("the replacement candidate should inherit predecessor resolution");
        let PendingSessionCandidateResolutionOutcome::Superseded(observed_second) =
            registry.resolve_completed(peer, predecessor_id, first_resolution.id)
        else {
            panic!("the stale first resolution must defer to the current candidate");
        };
        assert_eq!(observed_second.id, second_resolution.id);

        drop(second);
        second_resolution.completed().await;

        assert!(matches!(
            registry.resolve_completed(peer, predecessor_id, second_resolution.id),
            PendingSessionCandidateResolutionOutcome::Final {
                aborted_with_terminal: true
            }
        ));
    }

    #[tokio::test]
    async fn stale_aborted_resolution_waits_for_viable_successor() {
        let registry = PendingSessionCandidateRegistry::default();
        let peer = SecretKey::generate().public();
        let predecessor_id = Uuid::new_v4();
        let first = registry
            .try_install(peer, predecessor_id)
            .expect("the first candidate should claim the peer");
        let first_resolution = registry
            .claim_terminal_resolution(peer, predecessor_id)
            .expect("the predecessor should defer its terminal outcome");

        drop(first);
        first_resolution.completed().await;

        let second = registry
            .try_install(peer, predecessor_id)
            .expect("the viable successor should replace the aborted candidate");
        let second_resolution = registry
            .resolution_for(peer, predecessor_id)
            .expect("the predecessor should observe the viable successor");
        let PendingSessionCandidateResolutionOutcome::Superseded(observed_second) =
            registry.resolve_completed(peer, predecessor_id, first_resolution.id)
        else {
            panic!("stale completion must not resolve while a successor remains viable");
        };
        assert_eq!(observed_second.id, second_resolution.id);

        second.promote();
        observed_second.completed().await;

        assert!(matches!(
            registry.resolve_completed(peer, predecessor_id, observed_second.id),
            PendingSessionCandidateResolutionOutcome::Final {
                aborted_with_terminal: false
            }
        ));
    }

    #[tokio::test]
    async fn promoted_candidate_does_not_inherit_abort_outcome() {
        let registry = PendingSessionCandidateRegistry::default();
        let peer = SecretKey::generate().public();
        let predecessor_id = Uuid::new_v4();
        let candidate = registry
            .try_install(peer, predecessor_id)
            .expect("the candidate should claim the peer");
        let resolution = registry
            .claim_terminal_resolution(peer, predecessor_id)
            .expect("the predecessor should defer its terminal outcome");

        candidate.promote();
        resolution.completed().await;

        assert!(
            !resolution.aborted_with_terminal(),
            "promotion must preserve the pending call instead of terminalizing it"
        );
        assert!(
            registry.resolution_for(peer, predecessor_id).is_none(),
            "promotion must remove the resolved candidate"
        );
    }

    #[test]
    fn room_dial_in_flight_state_is_peer_scoped() {
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();
        let mut scheduler = RoomDialScheduler::default();
        scheduler.dials.insert(
            peer,
            RoomDialState {
                room_generation: 1,
                attempt_id: 1,
                retries: 0,
                next_attempt_at: Instant::now(),
                in_flight: true,
                has_session: false,
                has_live_session: false,
                cancel: CancellationToken::new(),
            },
        );

        assert!(scheduler.is_in_flight(peer));
        assert!(!scheduler.is_in_flight(other));
    }

    fn peers(count: usize) -> Vec<PublicKey> {
        (0..count).map(|_| SecretKey::generate().public()).collect()
    }

    #[test]
    fn caps_and_coalesces_ready_room_dials() {
        let peers = peers(ROOM_DIAL_CONCURRENCY + 2);
        let desired = peers.iter().copied().collect();
        let mut scheduler = RoomDialScheduler::default();
        let now = Instant::now();

        scheduler.reconcile(Some((1, desired)), &HashSet::new(), &HashSet::new(), now);
        let first = scheduler.take_ready(now, &HashSet::new());

        assert_eq!(first.len(), ROOM_DIAL_CONCURRENCY);
        assert!(scheduler.take_ready(now, &HashSet::new()).is_empty());
        assert_eq!(
            first
                .iter()
                .map(|launch| launch.peer)
                .collect::<HashSet<_>>()
                .len(),
            ROOM_DIAL_CONCURRENCY
        );
    }

    #[test]
    fn ignores_stale_completion_events() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let now = Instant::now();
        scheduler.reconcile(
            Some((1, HashSet::from([peer]))),
            &HashSet::new(),
            &HashSet::new(),
            now,
        );
        let launch = scheduler.take_ready(now, &HashSet::new()).pop().unwrap();

        scheduler.complete(
            RoomDialEvent {
                peer,
                room_generation: 2,
                attempt_id: launch.attempt_id,
            },
            now,
        );
        scheduler.complete(
            RoomDialEvent {
                peer,
                room_generation: launch.room_generation,
                attempt_id: launch.attempt_id.wrapping_add(1),
            },
            now,
        );

        let dial = scheduler.dials.get(&peer).unwrap();
        assert!(dial.in_flight);
        assert_eq!(dial.retries, 0);
    }

    #[test]
    fn defers_a_room_dial_while_a_direct_dial_owns_the_peer() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let now = Instant::now();
        scheduler.reconcile(
            Some((1, HashSet::from([peer]))),
            &HashSet::new(),
            &HashSet::new(),
            now,
        );

        assert!(scheduler.take_ready(now, &HashSet::from([peer])).is_empty());
        assert_eq!(scheduler.take_ready(now, &HashSet::new()).len(), 1);
    }

    #[test]
    fn cancels_replaced_or_removed_generations() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let now = Instant::now();
        scheduler.reconcile(
            Some((1, HashSet::from([peer]))),
            &HashSet::new(),
            &HashSet::new(),
            now,
        );
        let first_cancel = scheduler.dials[&peer].cancel.clone();

        scheduler.reconcile(
            Some((2, HashSet::from([peer]))),
            &HashSet::new(),
            &HashSet::new(),
            now,
        );
        let second_cancel = scheduler.dials[&peer].cancel.clone();
        assert!(first_cancel.is_cancelled());
        assert!(!second_cancel.is_cancelled());

        scheduler.reconcile(None, &HashSet::new(), &HashSet::new(), now);
        assert!(second_cancel.is_cancelled());
        assert!(scheduler.dials.is_empty());
    }

    #[test]
    fn backs_off_and_rearms_after_an_admitted_session_disappears() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let now = Instant::now();
        let desired = Some((1, HashSet::from([peer])));
        let active = HashSet::from([peer]);

        scheduler.reconcile(desired.clone(), &active, &active, now);
        scheduler.reconcile(desired.clone(), &HashSet::new(), &active, now);
        assert!(scheduler.take_ready(now, &HashSet::new()).is_empty());

        scheduler.reconcile(desired, &HashSet::new(), &HashSet::new(), now);
        assert!(scheduler.take_ready(now, &HashSet::new()).is_empty());
        let rearmed =
            scheduler.take_ready(now + ROOM_DIAL_EXISTING_SESSION_BACKOFF, &HashSet::new());
        assert_eq!(rearmed.len(), 1);
        assert_eq!(room_dial_backoff(1), Duration::from_millis(100));
        assert_eq!(room_dial_backoff(2), Duration::from_millis(200));
        assert_eq!(
            room_dial_backoff(99),
            Duration::from_millis(ROOM_DIAL_BACKOFF_MAX_MS)
        );
    }

    #[test]
    fn throttles_session_rearms_with_backoff_per_room_generation() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let now = Instant::now();

        assert!(scheduler.rearm(peer, 1, now));
        assert!(!scheduler.rearm(peer, 1, now));
        assert!(scheduler.rearm(peer, 1, now + room_dial_backoff(1)));
        assert!(!scheduler.rearm(peer, 1, now + room_dial_backoff(1)));
        assert!(scheduler.rearm(peer, 2, now + room_dial_backoff(1)));
    }

    #[test]
    fn stops_redialing_a_peer_after_the_retry_bound() {
        let peer = peers(1)[0];
        let mut scheduler = RoomDialScheduler::default();
        let mut now = Instant::now();

        scheduler.reconcile(
            Some((1, HashSet::from([peer]))),
            &HashSet::new(),
            &HashSet::new(),
            now,
        );

        for _ in 0..ROOM_DIAL_MAX_RETRIES {
            let launch = scheduler.take_ready(now, &HashSet::new()).pop().unwrap();
            scheduler.complete(
                RoomDialEvent {
                    peer,
                    room_generation: launch.room_generation,
                    attempt_id: launch.attempt_id,
                },
                now,
            );
            now += room_dial_backoff(ROOM_DIAL_MAX_RETRIES);
        }

        assert!(scheduler.take_ready(now, &HashSet::new()).is_empty());
    }

    #[tokio::test]
    async fn finished_room_predecessor_cannot_be_restored_after_replacement_aborts() {
        let (messages, _receiver) = channel(1);
        let session = || {
            SessionState::new(
                &messages,
                crate::internal::video::VideoSessions::new(String::new(), unbounded_channel().0),
            )
        };
        let predecessor = Arc::new(session());
        let replacement = session();

        replacement
            .defer_room_predecessor(Arc::clone(&predecessor))
            .await;
        predecessor.mark_finished();

        let predecessor = replacement.take_deferred_room_predecessor().await.unwrap();
        assert!(!predecessor.can_restore_room_predecessor());
    }

    fn parked_prompt() -> (JoinHandle<bool>, Arc<Notify>) {
        let cancel = Arc::new(Notify::new());
        let waiter = Arc::clone(&cancel);
        let handle = tokio::spawn(async move {
            waiter.notified().await;
            false
        });
        (handle, cancel)
    }

    #[tokio::test]
    async fn park_replacing_previous_cancels_previous_prompt() {
        let registry = PendingAcceptTransferRegistry::default();
        let call_slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        let (first_handle, first_cancel) = parked_prompt();
        let (second_handle, _second_cancel) = parked_prompt();

        registry.park(peer, None, first_handle, first_cancel.clone(), &call_slot);
        registry.park(
            peer,
            None,
            second_handle,
            Arc::new(Notify::new()),
            &call_slot,
        );

        timeout(Duration::from_secs(1), first_cancel.notified())
            .await
            .expect("a newer park must cancel the displaced prompt");
    }

    #[tokio::test]
    async fn take_valid_adopts_matching_pending_incoming_generation() {
        let registry = PendingAcceptTransferRegistry::default();
        let call_slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        call_slot
            .try_acquire_or_match(CallSlotState::PendingIncoming, peer)
            .unwrap();
        let owner = call_slot.snapshot().unwrap();
        let (handle, _cancel) = parked_prompt();

        registry.park(
            peer,
            Some(owner),
            handle,
            Arc::new(Notify::new()),
            &call_slot,
        );

        let adopted = registry.take_valid(peer, call_slot.snapshot().ok());
        assert!(
            adopted.is_some(),
            "a matching pending incoming generation must adopt the parked prompt"
        );
    }

    #[tokio::test]
    async fn take_valid_cancels_stale_generation_after_slot_reacquire() {
        let registry = PendingAcceptTransferRegistry::default();
        let call_slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        call_slot
            .try_acquire_or_match(CallSlotState::PendingIncoming, peer)
            .unwrap();
        let stale = call_slot.snapshot().unwrap();
        let (handle, cancel) = parked_prompt();
        registry.park(peer, Some(stale), handle, cancel.clone(), &call_slot);

        call_slot.release_if_match(stale).unwrap();
        call_slot
            .try_acquire_or_match(CallSlotState::PendingIncoming, peer)
            .unwrap();

        let adopted = registry.take_valid(peer, call_slot.snapshot().ok());
        assert!(
            adopted.is_none(),
            "a re-acquired slot owns a different generation; the stale prompt must not transfer"
        );
        timeout(Duration::from_secs(1), cancel.notified())
            .await
            .expect("the stale parked prompt must be cancelled");
    }

    #[tokio::test]
    async fn take_valid_cancels_parked_prompt_when_slot_is_idle() {
        let registry = PendingAcceptTransferRegistry::default();
        let call_slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        call_slot
            .try_acquire_or_match(CallSlotState::PendingIncoming, peer)
            .unwrap();
        let released = call_slot.snapshot().unwrap();
        let (handle, cancel) = parked_prompt();
        registry.park(peer, Some(released), handle, cancel.clone(), &call_slot);

        call_slot.release_if_match(released).unwrap();

        let adopted = registry.take_valid(peer, call_slot.snapshot().ok());
        assert!(
            adopted.is_none(),
            "an idle slot cannot back the parked prompt's generation"
        );
        timeout(Duration::from_secs(1), cancel.notified())
            .await
            .expect("the orphaned parked prompt must be cancelled");
    }

    #[tokio::test]
    async fn take_valid_none_generation_requires_pending_slot_for_peer() {
        let registry = PendingAcceptTransferRegistry::default();
        let call_slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();
        let (handle, cancel) = parked_prompt();
        registry.park(peer, None, handle, cancel, &call_slot);

        call_slot
            .try_acquire_or_match(CallSlotState::PendingOutgoing, other)
            .unwrap();
        let adopted = registry.take_valid(peer, call_slot.snapshot().ok());
        assert!(
            adopted.is_none(),
            "a slot pending for a different peer must not adopt the parked prompt"
        );

        let (handle, _cancel) = parked_prompt();
        registry.park(peer, None, handle, Arc::new(Notify::new()), &call_slot);
        call_slot
            .release_if_match(call_slot.snapshot().unwrap())
            .unwrap();
        call_slot
            .try_acquire_or_match(CallSlotState::PendingOutgoing, peer)
            .unwrap();
        let adopted = registry.take_valid(peer, call_slot.snapshot().ok());
        assert!(
            adopted.is_some(),
            "a simultaneous-dial pending slot for the peer must adopt the parked prompt"
        );
    }
}
