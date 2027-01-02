use super::*;
use crate::engine::TelepathyHandle;
use crate::engine::directory::CallStart;
use crate::engine::runtime::manager::{ManagerHandle, START_QUEUE_CAPACITY};
use crate::overlay::Overlay;
use crate::types::{
    CodecConfig, Contact, CoreEvent, NetworkConfig, ScreenshareConfig, SessionStatus,
};
use futures_util::poll;
use iroh::SecretKey;
use noq_proto::TransportError;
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

#[test]
fn other_accept_errors_still_warrant_a_warning() {
    for error in [
        ConnectionError::TimedOut,
        ConnectionError::CidsExhausted,
        TransportError::new(
            TransportErrorCode::PROTOCOL_VIOLATION,
            "invalid frame".into(),
        )
        .into(),
        TransportError::new(
            TransportErrorCode::INTERNAL_ERROR,
            "authentication failed".into(),
        )
        .into(),
    ] {
        assert!(!unauthenticated_initial(&error), "{error}");
    }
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
            let mut dial =
                pin!(sessions.open_session(peer, attempt, endpoint, scope, peer_scope, directory));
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
    let (served, ()) = tokio::join!(iteration.serve(queue, &mut starts, &target, &events), user);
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
