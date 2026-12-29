//! A peer whose process ends without a goodbye, as after a kill, a crash or a power loss, and
//! that is started again. Its contact still holds the session of the process that is gone, and
//! must tell that session from a slow one.

use crate::common::{
    ClientHarness, DEFAULT_SAMPLE_RATE, PendingAcceptProbe, build_client,
    build_client_with_accept_probe, call_state_snapshot, init_test_tracing, log_lines_containing,
    shared_relay_map, wait_for_connected, wait_for_log_line, wait_for_log_line_count,
};
use crate::scripted_peer::{
    ScriptedControl, ScriptedRecv, ScriptedSend, bind_scripted_peer, open_scripted_session,
    send_scripted_control,
};
use iroh::endpoint::Connection;
use iroh::{Endpoint, PublicKey, SecretKey};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact, SessionStatus};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

/// About how long the transport keeps a connection whose peer is silent.
const TRANSPORT_GIVES_UP: Duration = Duration::from_secs(30);

/// How long an offer waits for its prompt (`HELLO_TIMEOUT`), and the margin of its caller.
const OFFER_STANDS: Duration = Duration::from_secs(12);

type Host = MockAudioHost<MockAudioInput, MockAudioOutput>;
type Client = ClientHarness<Host>;
type ScriptedSession = (Endpoint, Connection, ScriptedSend, ScriptedRecv);

/// A runtime with one worker, which a test can hold up. What was started on it then
/// answers nothing and closes nothing, like a process that hangs or was killed.
struct HoldableRuntime(Option<tokio::runtime::Runtime>);

impl HoldableRuntime {
    fn new() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime to hold up");
        Self(Some(runtime))
    }

    fn spawn<T: Send + 'static>(
        &self,
        future: impl Future<Output = T> + Send + 'static,
    ) -> JoinHandle<T> {
        self.0.as_ref().expect("the runtime").spawn(future)
    }

    /// Holds the worker up for `time`, or for good. Returns once it is held, with a handle
    /// that resolves when it runs again.
    async fn hold(&self, time: Option<Duration>) -> JoinHandle<()> {
        let (held, is_held) = oneshot::channel();
        let released = self.spawn(async move {
            _ = held.send(());
            match time {
                Some(time) => std::thread::sleep(time),
                None => loop {
                    std::thread::park();
                },
            }
        });
        is_held.await.expect("the worker is held");
        released
    }
}

impl Drop for HoldableRuntime {
    fn drop(&mut self) {
        // A runtime must not be dropped inside another one.
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// The app, and a peer with a session to it whose new connections wait behind that session.
struct Contacts {
    app: Client,
    app_contact: Contact,
    app_states: Arc<Mutex<Vec<CallState>>>,
    prompts: PendingAcceptProbe,
    peer_key: SecretKey,
    peer_id: PublicKey,
}

impl Contacts {
    /// With `app_sorts_first` a second connection that the peer dials has to wait behind the
    /// first. The other way round it replaces the first at once.
    async fn new(app_sorts_first: bool) -> Self {
        init_test_tracing();
        let (lower, higher) = ordered_keys();
        let (app_key, peer_key) = if app_sorts_first {
            (lower, higher)
        } else {
            (higher, lower)
        };
        let app_contact = contact("Ifeoma Chukwu", &app_key);
        let peer_contact = contact("Jarosław Zieliński", &peer_key);
        let prompts = PendingAcceptProbe::default();
        let app_states = Arc::new(Mutex::new(Vec::new()));
        let app = build_client_with_accept_probe(
            shared_relay_map(),
            app_key,
            vec![peer_contact.clone()],
            &CodecConfig::new(true, true, 5.0),
            host(),
            app_states.clone(),
            prompts.clone(),
        )
        .await;
        Self {
            app,
            app_contact,
            app_states,
            prompts,
            peer_key,
            peer_id: peer_contact.get_peer_id(),
        }
    }

    /// Starts the peer's app on `runtime`. With `in_a_call` it calls the app, whose user
    /// accepts. The client stays on that runtime, where nothing shuts it down.
    async fn start_peer_on(&self, runtime: &HoldableRuntime, in_a_call: bool) {
        let (peer_key, app_contact) = (self.peer_key.clone(), self.app_contact.clone());
        let (started, is_started) = oneshot::channel();
        runtime.spawn(async move {
            let states = Arc::new(Mutex::new(Vec::new()));
            let peer = client(peer_key, &app_contact, states.clone()).await;
            peer.telepathy.start_session(&app_contact).await;
            wait_for_session(&peer, app_contact.get_peer_id()).await;
            if in_a_call {
                peer.telepathy.start_call(&app_contact).await.unwrap();
            }
            _ = started.send(());
            std::future::pending::<()>().await;
        });
        is_started.await.expect("the peer's app starts");
        wait_for_session(&self.app, self.peer_id).await;
        if in_a_call {
            self.prompts.wait_opened().await;
            self.prompts.accept();
            wait_for_connected(&self.app_states, "the app").await;
        }
    }

    /// Starts the peer's app again, which dials the app.
    async fn start_peer_again(&self) -> (Client, Arc<Mutex<Vec<CallState>>>) {
        let states = Arc::new(Mutex::new(Vec::new()));
        let peer = client(self.peer_key.clone(), &self.app_contact, states.clone()).await;
        peer.telepathy.start_session(&self.app_contact).await;
        wait_for_session(&peer, self.app_contact.get_peer_id()).await;
        (peer, states)
    }

    /// A scripted peer dials the app from a new endpoint on `runtime`.
    async fn dial_on(&self, runtime: &HoldableRuntime) -> ScriptedSession {
        let (peer_key, app_id) = (self.peer_key.clone(), self.app_contact.get_peer_id());
        runtime
            .spawn(async move {
                let endpoint = bind_scripted_peer(shared_relay_map(), peer_key).await;
                let (connection, send, recv) = open_scripted_session(&endpoint, app_id).await;
                (endpoint, connection, send, recv)
            })
            .await
            .expect("the scripted peer connects")
    }

    /// A scripted peer dials the app from an endpoint on `runtime`.
    async fn scripted_session_on(&self, runtime: &HoldableRuntime) -> ScriptedSession {
        let session = self.dial_on(runtime).await;
        wait_for_session(&self.app, self.peer_id).await;
        session
    }

    /// The same peer dials the app once more, from another endpoint. The connection waits
    /// behind the peer's session.
    async fn second_connection(&self) -> ScriptedSession {
        let endpoint = bind_scripted_peer(shared_relay_map(), self.peer_key.clone()).await;
        let (connection, send, recv) =
            open_scripted_session(&endpoint, self.app_contact.get_peer_id()).await;
        self.waits_behind_the_session().await;
        (endpoint, connection, send, recv)
    }

    /// Like [`Self::second_connection`], from an endpoint on `runtime`.
    async fn second_connection_on(&self, runtime: &HoldableRuntime) -> ScriptedSession {
        let session = self.dial_on(runtime).await;
        self.waits_behind_the_session().await;
        session
    }

    async fn waits_behind_the_session(&self) {
        wait_for_log_line(
            &[
                "session_collision_deferred_candidate",
                &self.peer_id.to_string(),
            ],
            "the second connection waits behind the session",
        )
        .await;
    }

    async fn session(&self) -> Option<Uuid> {
        self.app.telepathy.session_id(&self.peer_id).await
    }

    /// Waits until the app has read one more keep-alive on the peer's session, so that it
    /// heard the peer just now.
    async fn hears_a_keep_alive(&self, send: &mut ScriptedSend) {
        let peer = self.peer_id.to_string();
        let read = ["session_message_received", "KeepAlive", &peer];
        let before = log_lines_containing(&read).len();
        send_scripted_control(send, ScriptedControl::KeepAlive).await;
        wait_for_log_line_count(&read, before + 1, "the app reads the keep-alive").await;
    }

    /// Checks that `session` is still the peer's session and still asks the user.
    async fn assert_session_in_use(&self, session: Option<Uuid>, send: &mut ScriptedSend) {
        assert_eq!(self.session().await, session, "the session kept its place");
        send_scripted_control(send, ScriptedControl::hello(0x5107_11fe)).await;
        self.prompts.wait_opened().await;
    }
}

fn host() -> Host {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

fn contact(name: &str, key: &SecretKey) -> Contact {
    Contact::new(name.into(), key.public().to_string()).expect("a contact")
}

async fn client(
    identity: SecretKey,
    contact: &Contact,
    call_states: Arc<Mutex<Vec<CallState>>>,
) -> Client {
    let codec = CodecConfig::new(true, true, 5.0);
    let contacts = vec![contact.clone()];
    build_client(
        shared_relay_map(),
        identity,
        contacts,
        &codec,
        host(),
        call_states,
    )
    .await
}

async fn wait_for_session(client: &Client, peer: PublicKey) {
    let connected = SessionStatus::Connected {
        relayed: false,
        remote_address: String::new(),
    };
    client
        .session_status_probe
        .wait_for(peer.as_bytes(), connected)
        .await;
}

/// Two identities, the lower one first.
fn ordered_keys() -> (SecretKey, SecretKey) {
    let (first, second) = (SecretKey::generate(), SecretKey::generate());
    if first.public() < second.public() {
        (first, second)
    } else {
        (second, first)
    }
}

/// The message and the side of every end the frontend heard.
fn ends(states: &Arc<Mutex<Vec<CallState>>>) -> Vec<(String, bool)> {
    call_state_snapshot(states)
        .into_iter()
        .filter_map(|state| match state {
            CallState::CallEnded(message, remote) => Some((message, remote)),
            _ => None,
        })
        .collect()
}

/// The peer's app is killed, started again and calls the app at once. The user of the app
/// is asked, and the call starts.
async fn a_peer_that_was_killed_and_started_again_calls(app_sorts_first: bool) {
    // A real process takes longer to start. When the second run connects within a second
    // of the last datagram of the first, the app gives the first up one ping later.
    const STARTS_AGAIN_AFTER: Duration = Duration::from_secs(2);
    let contacts = Contacts::new(app_sorts_first).await;
    let first_run = HoldableRuntime::new();
    contacts.start_peer_on(&first_run, false).await;

    first_run.hold(None).await;
    tokio::time::sleep(STARTS_AGAIN_AFTER).await;
    let (peer, peer_states) = contacts.start_peer_again().await;
    peer.telepathy
        .start_call(&contacts.app_contact)
        .await
        .unwrap();

    // An offer that is not shown within ten seconds is over.
    tokio::time::timeout(OFFER_STANDS, contacts.prompts.wait_opened())
        .await
        .expect("the app's user is asked while the offer stands");
    contacts.prompts.accept();
    wait_for_connected(&contacts.app_states, "the app").await;
    wait_for_connected(&peer_states, "the peer that was started again").await;
    let peer_ends = ends(&peer_states);
    peer.telepathy.end_call().await;
    peer.telepathy.shutdown().await;
    contacts.app.telepathy.shutdown().await;

    assert_eq!(
        peer_ends,
        Vec::new(),
        "the call of the peer's second run goes on"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_was_killed_and_started_again_can_call_a_contact_that_sorts_first() {
    a_peer_that_was_killed_and_started_again_calls(true).await;
}

/// Here the new connection replaces the session of the first run when it arrives.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_was_killed_and_started_again_can_call_a_contact_that_sorts_last() {
    a_peer_that_was_killed_and_started_again_calls(false).await;
}

/// The peer's app is killed during a call and started again. The app's call ends as on a
/// connection that timed out, long before the transport would notice, and the peer can call
/// again.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_with_a_peer_that_was_killed_ends_when_the_peer_is_back() {
    let contacts = Contacts::new(true).await;
    let first_run = HoldableRuntime::new();
    contacts.start_peer_on(&first_run, true).await;

    first_run.hold(None).await;
    let killed_at = Instant::now();
    let (peer, peer_states) = contacts.start_peer_again().await;

    while ends(&contacts.app_states).is_empty() {
        assert!(
            killed_at.elapsed() < TRANSPORT_GIVES_UP / 2,
            "the call with the process that is gone must end when its next run has connected"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let app_ends = ends(&contacts.app_states);
    peer.telepathy
        .start_call(&contacts.app_contact)
        .await
        .unwrap();
    contacts.prompts.wait_opened_count(2).await;
    contacts.prompts.accept();
    wait_for_connected(&peer_states, "the peer that was started again").await;
    peer.telepathy.end_call().await;
    peer.telepathy.shutdown().await;
    contacts.app.telepathy.shutdown().await;

    assert_eq!(
        app_ends,
        [("The call ended unexpectedly".to_string(), false)]
    );
}

/// The peer's transport answers late, after more than half the time that the app allows a
/// peer that is there. Its session stays, although a second connection of the peer waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_peer_answers_late_keeps_its_place_before_a_newer_connection() {
    const LATE: Duration = Duration::from_secs(5);
    let contacts = Contacts::new(true).await;
    let slow = HoldableRuntime::new();
    let (_endpoint, _connection, mut send, _recv) = contacts.scripted_session_on(&slow).await;
    let session = contacts.session().await;

    contacts.hears_a_keep_alive(&mut send).await;
    let answers_again = slow.hold(Some(LATE)).await;
    let _second = contacts.second_connection().await;
    answers_again.await.unwrap();

    contacts.assert_session_in_use(session, &mut send).await;
    contacts.app.telepathy.shutdown().await;
}

/// The newer connection has gone again when the session has been silent for long enough.
/// Nothing waits to take the session's place, so it stays for the transport to judge.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_session_keeps_its_place_once_the_newer_connection_is_gone() {
    const GAP: Duration = Duration::from_secs(10);
    let contacts = Contacts::new(true).await;
    let network = HoldableRuntime::new();
    let (_endpoint, _connection, mut send, _recv) = contacts.scripted_session_on(&network).await;
    let session = contacts.session().await;

    contacts.hears_a_keep_alive(&mut send).await;
    let back = network.hold(Some(GAP)).await;
    let (second, connection, _send, _recv) = contacts.second_connection().await;
    connection.close(0_u32.into(), b"the second run is gone too");
    second.close().await;
    back.await.unwrap();

    contacts.assert_session_in_use(session, &mut send).await;
    contacts.app.telepathy.shutdown().await;
}

/// Two dials that crossed leave a connection waiting behind the session for good, on which
/// the peer is heard. A gap on the session's path, shorter than the transport bears, must
/// not move the session then.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_heard_beside_a_newer_connection_survives_a_later_silence() {
    const GAP: Duration = Duration::from_secs(12);
    let contacts = Contacts::new(true).await;
    let network = HoldableRuntime::new();
    let (_endpoint, _connection, mut send, _recv) = contacts.scripted_session_on(&network).await;
    let session = contacts.session().await;
    let _second = contacts.second_connection().await;
    contacts.hears_a_keep_alive(&mut send).await;

    network.hold(Some(GAP)).await.await.unwrap();

    contacts.assert_session_in_use(session, &mut send).await;
    contacts.app.telepathy.shutdown().await;
}

/// The peer is away from both its connections, as when its device sleeps, and comes back on
/// the newer one first. Its session waits for it, and then for its answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_peer_is_away_from_both_connections_waits_for_it() {
    let contacts = Contacts::new(true).await;
    let (first, second) = (HoldableRuntime::new(), HoldableRuntime::new());
    let (_endpoint, _connection, mut send, _recv) = contacts.scripted_session_on(&first).await;
    let session = contacts.session().await;

    contacts.hears_a_keep_alive(&mut send).await;
    let first_is_back = first.hold(Some(Duration::from_secs(12))).await;
    let _second = contacts.second_connection_on(&second).await;
    let second_is_back = second.hold(Some(Duration::from_secs(9))).await;
    second_is_back.await.unwrap();
    first_is_back.await.unwrap();

    contacts.assert_session_in_use(session, &mut send).await;
    contacts.app.telepathy.shutdown().await;
}

/// The same during a call, where the peer comes back on its session first. The call goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_with_a_peer_that_is_away_from_both_connections_goes_on() {
    const AWAY: Duration = Duration::from_secs(10);
    let contacts = Contacts::new(true).await;
    let (in_the_call, second) = (HoldableRuntime::new(), HoldableRuntime::new());
    contacts.start_peer_on(&in_the_call, true).await;
    let session = contacts.session().await;

    let call_is_back = in_the_call.hold(Some(AWAY)).await;
    let _second = contacts.second_connection_on(&second).await;
    second.hold(Some(AWAY)).await;
    call_is_back.await.unwrap();

    assert_eq!(ends(&contacts.app_states), Vec::new(), "the call goes on");
    assert_eq!(contacts.session().await, session, "on the same session");
    contacts.app.telepathy.shutdown().await;
}
