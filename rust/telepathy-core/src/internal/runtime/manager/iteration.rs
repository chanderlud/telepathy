//! One endpoint and all the work that must finish before the next bind.
use crate::internal::directory::{CurrentDirectory, DirectoryHandle};
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::runtime::{
    JoinHandle, PeerScope, RuntimeSnapshot,
    room_dials::{RoomDialEvent, RoomDialScheduler},
    spawn_task,
};
use crate::internal::session::Sessions;
use crate::internal::{Result, error::ErrorKind};
use crate::types::ManagerState;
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
mod tests {
    use super::*;
    use crate::internal::TelepathyHandle;
    use crate::internal::directory::CallStart;
    use crate::internal::runtime::manager::{ManagerHandle, START_QUEUE_CAPACITY};
    use crate::overlay::Overlay;
    use crate::types::{
        CodecConfig, Contact, CoreEvent, NetworkConfig, ScreenshareConfig, SessionStatus,
    };
    use futures_util::poll;
    use iroh::SecretKey;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::pin::pin;
    use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
    use tokio::sync::{
        Notify,
        mpsc::{UnboundedReceiver, unbounded_channel},
    };
    use tokio::time::timeout;

    type Handle = TelepathyHandle<MockAudioHost<MockAudioInput, MockAudioOutput>>;

    /// An iteration that has not served yet, and what the frontend hears of it.
    struct Prepared {
        handle: Handle,
        target: RuntimeSnapshot,
        endpoint: Endpoint,
        heard: UnboundedReceiver<String>,
    }

    impl Prepared {
        async fn new(contacts: Vec<Contact>) -> Self {
            let (events, heard) = unbounded_channel();
            let handle = handle(move |event| match event {
                CoreEvent::Session { status, .. } => events.send(format!("{status:?}")).unwrap(),
                CoreEvent::Manager(state) => events.send(format!("{state:?}")).unwrap(),
                _ => {}
            });
            assert!(handle.runtime.mark_manager_started());
            let key = SecretKey::generate();
            handle
                .runtime
                .set_identity(key.clone(), contacts, vec![])
                .await;
            Self {
                target: handle.runtime.desired_runtime().unwrap(),
                endpoint: endpoint(key).await,
                handle,
                heard,
            }
        }

        fn iteration(&self) -> Iteration<'_, MockAudioHost<MockAudioInput, MockAudioOutput>> {
            Iteration::new(
                &self.handle.sessions,
                &self.handle.directories,
                self.endpoint.clone(),
                self.target.cancellation.child_token(),
            )
        }

        async fn heard(&mut self) -> Vec<String> {
            self.handle.events.flush_invocations().await;
            std::iter::from_fn(|| self.heard.try_recv().ok()).collect()
        }
    }

    fn handle(on_event: impl Fn(CoreEvent) + Send + Sync + 'static) -> Handle {
        TelepathyHandle::new(
            MockAudioHost::new(MockAudioInput::default(), 48_000, MockAudioOutput, 48_000),
            &NetworkConfig::default(),
            &ScreenshareConfig::default(),
            &Overlay::default(),
            &CodecConfig::default(),
            Arc::new(move |event| {
                on_event(event);
                Box::pin(async { Ok(()) })
            }),
        )
    }

    /// It finds no address for any contact, so each dial fails at once.
    async fn endpoint(key: SecretKey) -> Endpoint {
        Endpoint::builder(iroh::endpoint::presets::Minimal)
            .secret_key(key)
            .relay_mode(iroh::RelayMode::Disabled)
            .clear_ip_transports()
            .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .unwrap()
            .bind()
            .await
            .unwrap()
    }

    fn contact(nickname: &str) -> Contact {
        let peer = SecretKey::generate().public();
        Contact::new(nickname.into(), peer.to_string()).unwrap()
    }

    /// The dial has told the frontend that it failed, and its worker has not exited yet.
    #[tokio::test]
    async fn a_start_right_after_a_failed_dial_is_dialed_once_the_worker_exits() {
        let (statuses, mut heard) = unbounded_channel();
        let reported = Arc::new(Notify::new());
        let handle = {
            let reported = Arc::clone(&reported);
            handle(move |event| {
                if let CoreEvent::Session { status, .. } = event {
                    if matches!(status, SessionStatus::Inactive) {
                        reported.notify_one();
                    }
                    statuses.send(format!("{status:?}")).unwrap();
                }
            })
        };
        let runtime = &handle.runtime;
        assert!(runtime.mark_manager_started());
        let key = SecretKey::generate();
        runtime.set_identity(key.clone(), vec![], vec![]).await;
        let target = runtime.desired_runtime().unwrap();
        let endpoint = endpoint(key).await;
        let contact = contact("Bob Okafor");
        let peer = contact.get_peer_id();
        runtime.update_contact(contact.clone());

        let mut iteration = Iteration::new(
            &handle.sessions,
            &handle.directories,
            endpoint.clone(),
            target.cancellation.child_token(),
        );
        let attempt = iteration.directory.begin_direct_attempt(peer).await;
        let running = RunningDial {
            attempt,
            redial: None,
        };
        iteration.direct_dials.insert(peer, running);
        let exit = Arc::new(Notify::new());
        iteration.workers.push(spawn_task({
            let sessions = handle.sessions.clone();
            let peer_scope = runtime.desired_peer_scope(peer).unwrap();
            let (scope, directory) = (iteration.scope.clone(), iteration.directory.clone());
            let exit = Arc::clone(&exit);
            async move {
                let mut dial = pin!(
                    sessions.open_session(peer, attempt, endpoint, scope, peer_scope, directory)
                );
                select! {
                    biased;
                    () = reported.notified() => {}
                    () = &mut dial => panic!("the worker exits before the test can hold it"),
                }
                exit.notified().await;
                dial.await;
                WorkerExit::Direct(peer)
            }
        }));

        let events = handle.events.clone();
        let (queue, mut starts) = channel(START_QUEUE_CAPACITY);
        let user = async {
            let mut hear = async || timeout(Duration::from_secs(5), heard.recv()).await;
            assert_eq!(hear().await.unwrap().unwrap(), "Connecting");
            assert_eq!(hear().await.unwrap().unwrap(), "Inactive");
            let manager = ManagerHandle::default();
            manager.start_session(runtime, &contact).await.unwrap();
            for _ in 0..100 {
                tokio::task::yield_now().await;
            }
            exit.notify_one();
            assert_eq!(hear().await.expect("nothing dials").unwrap(), "Connecting");
            assert_eq!(hear().await.unwrap().unwrap(), "Inactive");
            let another = timeout(Duration::from_millis(200), heard.recv()).await;
            assert!(another.is_err(), "the start is dialed twice");
            runtime.stop_manager.cancel();
        };
        let (served, ()) =
            tokio::join!(iteration.serve(queue, &mut starts, &target, &events), user);
        served.unwrap();
        iteration.drain(&events).await.unwrap();
    }
    /// The runtime is replaced or shut down while its endpoint is still being set up.
    #[tokio::test]
    async fn an_iteration_that_is_over_before_it_serves_dials_nobody() {
        for contacts in [vec![], vec![contact("Amélie")]] {
            for shutdown in [true, false] {
                let mut prepared = Prepared::new(contacts.clone()).await;
                let mut iteration = prepared.iteration();
                let (queue, mut starts) = channel(START_QUEUE_CAPACITY);
                if shutdown {
                    prepared.handle.runtime.stop_manager.cancel();
                } else {
                    iteration.scope.cancel();
                }

                let events = &prepared.handle.events;
                let served = iteration.serve(queue, &mut starts, &prepared.target, events);
                timeout(Duration::from_secs(5), served)
                    .await
                    .expect("it serves an iteration that is over")
                    .unwrap();

                iteration.drain(events).await.unwrap();
                assert_eq!(prepared.heard().await, ["Stopped"]);
            }
        }
    }

    #[tokio::test]
    async fn an_iteration_whose_directory_fails_ends_and_releases_its_endpoint() {
        let mut prepared = Prepared::new(vec![]).await;
        let mut iteration = prepared.iteration();
        let (queue, mut starts) = channel(START_QUEUE_CAPACITY);
        let events = &prepared.handle.events;
        // It has to run before it can fail.
        assert!(iteration.directory.sessions().await.is_empty());
        iteration.directory_task.as_ref().unwrap().abort();

        let served = iteration.serve(queue, &mut starts, &prepared.target, events);
        let served = timeout(Duration::from_secs(5), served).await;

        let error = served.expect("it serves without a directory").unwrap_err();
        assert!(matches!(error.kind, ErrorKind::SessionDirectoryStopped));
        let drained = timeout(Duration::from_secs(5), iteration.drain(events)).await;
        drained.expect("the drain waits").unwrap_err();
        assert!(prepared.endpoint.is_closed());
        assert_eq!(prepared.heard().await.last().unwrap(), "Stopped");
    }

    #[tokio::test]
    async fn a_worker_that_panics_during_the_drain_does_not_hold_it_up() {
        let mut prepared = Prepared::new(vec![]).await;
        let iteration = prepared.iteration();
        let scope = iteration.scope.clone();
        iteration.workers.push(spawn_task(async move {
            scope.cancelled().await;
            panic!("the worker failed");
        }));
        let (finished, last) = unbounded_channel();
        let scope = iteration.scope.clone();
        iteration.workers.push(spawn_task(async move {
            scope.cancelled().await;
            for _ in 0..10 {
                tokio::task::yield_now().await;
            }
            finished.send(()).unwrap();
            WorkerExit::Incoming
        }));

        let drained = iteration.drain(&prepared.handle.events);
        let drained = timeout(Duration::from_secs(5), drained).await;

        let error = drained.expect("the drain waits").unwrap_err();
        assert!(error.to_string().contains("the worker failed"), "{error}");
        assert_eq!(last.len(), 1, "the drain leaves a worker behind");
        assert!(prepared.endpoint.is_closed());
        assert_eq!(prepared.heard().await, ["Stopped"]);
    }

    /// Both starts are out of date when the manager gets to them.
    #[tokio::test]
    async fn starts_of_an_earlier_attempt_or_a_removed_contact_dial_nobody() {
        let mut prepared = Prepared::new(vec![]).await;
        let mut iteration = prepared.iteration();
        let runtime = &prepared.handle.runtime;
        let (retried, removed) = (contact("Noor"), contact("José"));
        let directory = iteration.directory.clone();
        let (queue, mut starts) = channel(START_QUEUE_CAPACITY);
        for contact in [&retried, &removed] {
            runtime.update_contact(contact.clone());
            let id = directory.begin_direct_attempt(contact.peer_id).await;
            queue.send((contact.peer_id, id)).await.unwrap();
        }
        directory.complete_direct_attempt(retried.peer_id, 1).await;
        assert_eq!(directory.begin_direct_attempt(retried.peer_id).await, 2);
        runtime.retire_contact(removed.peer_id);
        let events = &prepared.handle.events;
        let call = async |contact: &Contact| {
            let operation = CancellationToken::new();
            directory
                .start_call(contact.peer_id, operation, Default::default())
                .await
        };

        let user = async {
            // The call to a contact nobody dials has nothing to wait for.
            while !matches!(call(&removed).await, CallStart::NoSession) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(matches!(call(&retried).await, CallStart::Wait(_)));
            runtime.stop_manager.cancel();
        };
        let serving = async {
            tokio::join!(
                iteration.serve(queue, &mut starts, &prepared.target, events),
                user
            )
        };
        let (served, ()) = timeout(Duration::from_secs(5), serving).await.unwrap();

        served.unwrap();
        iteration.drain(events).await.unwrap();
        assert_eq!(prepared.heard().await, ["Active", "Stopped"]);
    }

    /// A dial and the selection of a microphone hold the requests.
    #[tokio::test]
    async fn requests_the_user_takes_back_do_not_wait_for_what_holds_them() {
        let prepared = Prepared::new(vec![]).await;
        let mut iteration = prepared.iteration();
        let (queue, mut starts) = channel(START_QUEUE_CAPACITY);
        let (handle, contact) = (&prepared.handle, contact("Saoirse"));
        iteration
            .directory
            .begin_direct_attempt(contact.peer_id)
            .await;
        let user = async {
            handle
                .runtime
                .await_runtime_applied(None, None)
                .await
                .unwrap();
            let operation = CancellationToken::new();
            let mut call = pin!(handle.start_call_with_operation(&contact, &operation));
            let selecting = handle.audio.input_device.lock().await;
            let mut audio_test = pin!(handle.audio_test());
            for _ in 0..20 {
                assert!(poll!(call.as_mut()).is_pending());
                assert!(poll!(audio_test.as_mut()).is_pending());
                tokio::task::yield_now().await;
            }

            operation.cancel();
            let call = timeout(Duration::from_secs(5), call).await;
            let ended = async { tokio::join!(audio_test, handle.end_call()) };
            let ended = timeout(Duration::from_secs(2), ended).await;

            drop(selecting);
            handle.runtime.stop_manager.cancel();
            (call, ended)
        };
        let (served, (call, ended)) = tokio::join!(
            iteration.serve(queue, &mut starts, &prepared.target, &handle.events),
            user
        );

        served.unwrap();
        iteration.drain(&handle.events).await.unwrap();
        assert_eq!(call.expect("the call waits for the dial").unwrap(), None);
        let (audio_test, ()) = ended.expect("the audio test waits for the microphone");
        audio_test.unwrap();
    }
}
