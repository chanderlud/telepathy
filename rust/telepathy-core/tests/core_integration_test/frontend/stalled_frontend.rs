//! No resource owner waits for the frontend: a frontend that stops answering
//! observations holds no call slot, device, session worker or shutdown.
//!
//! Coverage rows C1 to C5 of phase 1 of
//! docs/plans/2026-12-18-002-fix-network-race-audit-findings-plan.md.
use crate::common::*;
use iroh::{PublicKey, SecretKey};
use std::future::Future;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::call::slot::{CallSlot, CallSlotState};
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{
    CallState, ChatMessage, CodecConfig, Contact, ScreenshareConfig, SessionStatus, Statistics,
};
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::CancellationToken;

/// How long any step may take once its trigger happened. Every step under test
/// finishes in well under a second when nothing waits for the frontend.
const BOUND: Duration = Duration::from_secs(8);

type Peer = ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>;
type StalledHandle = RecordingTelepathyHandle<CallbackCapturingAudioHost>;
type States = Arc<Mutex<Vec<CallState>>>;

fn identity(nickname: &str) -> (SecretKey, Contact) {
    let key = SecretKey::generate();
    let contact = Contact::new(nickname.to_owned(), key.public().to_string()).unwrap();
    (key, contact)
}

fn codec() -> CodecConfig {
    CodecConfig::new(true, true, 5.0)
}

/// A regular test client that knows `contact` but dials nobody on its own.
async fn peer(key: SecretKey, contact: &Contact, states: States) -> Peer {
    build_client_with_lookup_contacts(
        shared_relay_map(),
        key,
        vec![contact.clone()],
        &codec(),
        MockAudioHost::default(),
        states,
    )
    .await
}

/// Polls `condition` until it holds, failing with `describe()` after [`BOUND`].
async fn eventually(mut condition: impl FnMut() -> bool, describe: impl Fn() -> String) {
    let deadline = Instant::now() + BOUND;
    while !condition() {
        assert!(Instant::now() < deadline, "{}", describe());
        sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_for_session<H>(handle: &RecordingTelepathyHandle<H>, contact: &Contact, label: &str)
where
    H: telepathy_audio::devices::AudioHost + Send + Sync + Clone + 'static,
{
    let deadline = Instant::now() + BOUND;
    while handle.session_id(&contact.get_peer_id()).await.is_none() {
        assert!(
            Instant::now() < deadline,
            "{label} never admitted a session with {}",
            contact.get_peer_id()
        );
        sleep(Duration::from_millis(20)).await;
    }
}

/// A frontend that records every observation when it is invoked and, once
/// parked, stops answering: every later observation, statistics post and
/// contact lookup waits until the test releases it.
#[derive(Default)]
struct StalledFrontend {
    contacts: Vec<Contact>,
    park_all: AtomicBool,
    park_chat: AtomicBool,
    release: CancellationToken,
    call_states: States,
    slot: OnceLock<CallSlot>,
    slot_at_call_ended: Mutex<Vec<CallSlotState>>,
    parked_lookups: AtomicUsize,
    parked_statuses: AtomicUsize,
    parked_statistics: AtomicUsize,
    chats: AtomicUsize,
    /// Chat deliveries the core still holds. Each owns its message.
    unanswered_chats: Arc<AtomicUsize>,
}

/// Counts one chat delivery until the core drops it.
struct UnansweredChat(Arc<AtomicUsize>);

impl UnansweredChat {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Relaxed);
        Self(Arc::clone(count))
    }
}

impl Drop for UnansweredChat {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Relaxed);
    }
}

impl StalledFrontend {
    fn new(contacts: Vec<Contact>) -> Arc<Self> {
        Arc::new(Self {
            contacts,
            ..Default::default()
        })
    }

    fn park_everything(&self) {
        self.park_all.store(true, Relaxed);
    }

    fn park_chat(&self) {
        self.park_chat.store(true, Relaxed);
    }

    /// Decided when the callback is invoked, which is when the frontend sees it.
    fn parks(&self, counter: &AtomicUsize) -> bool {
        let parks = self.park_all.load(Relaxed);
        if parks {
            counter.fetch_add(1, Relaxed);
        }
        parks
    }

    fn hold(self: &Arc<Self>, parked: bool) -> impl Future<Output = ()> + Send + 'static {
        let release = self.release.clone();
        async move {
            if parked {
                release.cancelled().await;
            }
        }
    }

    fn states(&self) -> Vec<CallState> {
        call_state_snapshot(&self.call_states)
    }

    fn slot_state(&self) -> CallSlotState {
        self.slot.get().expect("slot recorded").current()
    }

    fn call_ended(&self) -> bool {
        self.states()
            .iter()
            .any(|state| matches!(state, CallState::CallEnded(..)))
    }

    fn callbacks(self: &Arc<Self>) -> RecordingCoreCallbacks {
        let frontend = Arc::clone(self);
        let get_contact: ResolveContact = resolve_contact(move |peer_id| {
            let contact = frontend
                .contacts
                .iter()
                .find(|contact| contact.get_peer_id().as_bytes()[..] == peer_id[..])
                .cloned();
            let hold = frontend.hold(frontend.parks(&frontend.parked_lookups));
            Box::pin(async move {
                hold.await;
                contact
            })
        });

        let frontend = Arc::clone(self);
        let session_status: Observe<(SessionStatus, PublicKey)> =
            observe(move |_| Box::pin(frontend.hold(frontend.parks(&frontend.parked_statuses))));

        let frontend = Arc::clone(self);
        let call_state: Observe<CallState> = observe(move |state: CallState| {
            // Recorded on first poll, which is when the Flutter binding calls
            // Dart: a callback future that is built but never polled is never
            // seen by the frontend.
            let frontend = Arc::clone(&frontend);
            Box::pin(async move {
                if matches!(state, CallState::CallEnded(..)) {
                    let slot = frontend.slot_state();
                    frontend.slot_at_call_ended.lock().unwrap().push(slot);
                }
                frontend.call_states.lock().unwrap().push(state);
                frontend.hold(frontend.park_all.load(Relaxed)).await;
            })
        });

        let frontend = Arc::clone(self);
        let message_received: Observe<ChatMessage> = observe(move |_| {
            frontend.chats.fetch_add(1, Relaxed);
            let parked = frontend.park_all.load(Relaxed) || frontend.park_chat.load(Relaxed);
            let hold = frontend.hold(parked);
            let unanswered = UnansweredChat::new(&frontend.unanswered_chats);
            Box::pin(async move {
                let _unanswered = unanswered;
                hold.await;
            })
        });

        let frontend = Arc::clone(self);
        let statistics: Observe<Statistics> =
            observe(move |_| Box::pin(frontend.hold(frontend.parks(&frontend.parked_statistics))));

        // Manager states, video lifecycle events and accept prompts stay
        // answered: the manager waits for Starting, and parking manager states
        // is covered by the manager-stopped regression tests. The contact list
        // stays empty because Alice dials nobody; lookups go through
        // `get_contact`.
        RecordingCoreCallbacks {
            contacts: Vec::new(),
            session_status: Some(session_status),
            call_state: Some(call_state),
            message_received: Some(message_received),
            get_contact: Some(get_contact),
            statistics: Some(statistics),
            manager_state: None,
            video_lifecycle: None,
            get_accept_handle: None,
            exact_lifecycle: None,
        }
    }
}

/// Alice runs on the stalled frontend. She dials nobody; peers dial her.
async fn stalled_client(
    key: &SecretKey,
    frontend: &Arc<StalledFrontend>,
    host: CallbackCapturingAudioHost,
) -> StalledHandle {
    init_test_tracing();
    let network = in_process_network_config(0, shared_relay_map());
    let mut handle = TelepathyHandle::new(
        host,
        &network,
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &codec(),
        frontend.callbacks(),
    );
    let _ = frontend.slot.set(handle.call_slot().clone());
    start_ready_manager(&mut handle, key).await;
    handle
}

fn plain_host() -> CallbackCapturingAudioHost {
    CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new())
}

/// Bob dials Alice and calls her; both sides reach Connected.
async fn connect_call(
    alice: &StalledHandle,
    frontend: &StalledFrontend,
    bob: &Peer,
    contacts: (&Contact, &Contact),
    bob_states: &States,
) {
    let (alice_contact, bob_contact) = contacts;
    bob.telepathy.start_session(alice_contact).await;
    wait_for_session(alice, bob_contact, "alice").await;
    wait_for_session(&bob.telepathy, alice_contact, "bob").await;
    bob.telepathy
        .start_call(alice_contact)
        .await
        .expect("bob starts a call to alice");
    wait_for_connected(&frontend.call_states, "alice").await;
    wait_for_connected(bob_states, "bob").await;
}

/// C1: every frontend observation is parked at once (call state, session
/// status, chat, statistics and a contact lookup) through a direct call, a
/// room and teardown. The call slot is released each time and shutdown
/// completes while all of them are still unanswered.
#[tokio::test(flavor = "multi_thread")]
async fn frontend_events_parked_frontend_holds_no_call_room_or_shutdown() {
    let (alice_key, alice_contact) = identity("Alice Nakamura");
    let (bob_key, bob_contact) = identity("Bób Ødegård");
    let (carol_key, carol_contact) = identity("Carol 李");
    let frontend = StalledFrontend::new(vec![bob_contact.clone(), carol_contact.clone()]);
    let _release = frontend.release.clone().drop_guard();
    let alice = stalled_client(&alice_key, &frontend, plain_host()).await;
    let bob_states = States::default();
    let bob = peer(bob_key, &alice_contact, bob_states.clone()).await;
    let carol = peer(carol_key, &alice_contact, States::default()).await;
    connect_call(
        &alice,
        &frontend,
        &bob,
        (&alice_contact, &bob_contact),
        &bob_states,
    )
    .await;

    // From here on Alice's frontend answers nothing.
    frontend.park_everything();
    carol.telepathy.start_session(&alice_contact).await;
    let mut chat = bob.telepathy.build_chat(
        &alice_contact,
        "Are you still there? 👀".to_owned(),
        vec![(
            "route.txt".to_owned(),
            "Gate B12 → Hall 3".as_bytes().to_vec(),
        )],
    );
    bob.telepathy
        .send_chat(&mut chat)
        .await
        .expect("bob sends chat during the call");
    eventually(
        || {
            frontend.parked_lookups.load(Relaxed) > 0
                && frontend.parked_statuses.load(Relaxed) > 0
                && frontend.parked_statistics.load(Relaxed) > 0
                && frontend.chats.load(Relaxed) > 0
        },
        || {
            format!(
                "C1: every observation kind should be parked at once: lookups {}, statuses {}, \
                 statistics {}, chats {}",
                frontend.parked_lookups.load(Relaxed),
                frontend.parked_statuses.load(Relaxed),
                frontend.parked_statistics.load(Relaxed),
                frontend.chats.load(Relaxed),
            )
        },
    )
    .await;

    // Bob hangs up. Alice's call must end although her frontend answers
    // neither the chat, the statistics nor the terminal CallEnded.
    bob.telepathy.end_call().await;
    eventually(
        || frontend.call_ended() && frontend.slot_state() == CallSlotState::Idle,
        || {
            format!(
                "C1: alice's call must end and release its slot while her frontend is parked; \
                 observed {:?}, slot {:?}",
                frontend.states(),
                frontend.slot_state()
            )
        },
    )
    .await;

    // A room on the same parked frontend: Waiting is never answered.
    alice
        .join_room(Vec::new())
        .await
        .expect("alice opens a room while her frontend is parked");
    eventually(
        || {
            frontend
                .states()
                .iter()
                .any(|state| matches!(state, CallState::Waiting))
                && frontend.slot_state() == CallSlotState::RoomCall
        },
        || {
            format!(
                "C1: the room never started: observed {:?}",
                frontend.states()
            )
        },
    )
    .await;
    timeout(BOUND, alice.end_call())
        .await
        .expect("C1: ending the room must not wait for the frontend");
    assert_eq!(
        frontend.slot_state(),
        CallSlotState::Idle,
        "C1: the room must release the slot while its Waiting observation is parked"
    );

    let shutdown = timeout(BOUND, alice.shutdown()).await;
    frontend.release.cancel();
    if shutdown.is_err() {
        alice.shutdown().await;
    }
    bob.telepathy.shutdown().await;
    carol.telepathy.shutdown().await;
    assert!(
        shutdown.is_ok(),
        "C1: shutdown() must complete while every observation and Carol's contact lookup \
         are still parked"
    );
}

/// C2, the accept worker: Bob dials Alice and her frontend never answers the
/// lookup for him. Shutdown must abandon that lookup.
#[tokio::test(flavor = "multi_thread")]
async fn frontend_events_shutdown_abandons_contact_lookup_parked_in_accept_worker() {
    init_test_tracing();
    let (alice_key, alice_contact) = identity("Alice Nakamura");
    let (bob_key, bob_contact) = identity("Bob Okafor");
    let alice = peer(alice_key, &bob_contact, States::default()).await;
    let bob = peer(bob_key, &alice_contact, States::default()).await;
    alice
        .contact_lookup_probe
        .park_next(bob_contact.get_peer_id().as_bytes());
    bob.telepathy.start_session(&alice_contact).await;
    alice.contact_lookup_probe.wait_parked().await;

    let shutdown = timeout(BOUND, alice.telepathy.shutdown()).await;
    alice.contact_lookup_probe.release_parked();
    if shutdown.is_err() {
        alice.telepathy.shutdown().await;
    }
    bob.telepathy.shutdown().await;
    assert!(
        shutdown.is_ok(),
        "C2: shutdown() waited for the frontend to answer the accept worker's get_contact; \
         the lookup must be abandoned with the iteration"
    );
}

/// C2, the dial worker: Alice dials Bob and her frontend never answers the
/// lookup that precedes the session's admission.
#[tokio::test(flavor = "multi_thread")]
async fn frontend_events_shutdown_abandons_contact_lookup_parked_in_dial_worker() {
    init_test_tracing();
    let (alice_key, alice_contact) = identity("Alice Nakamura");
    let (bob_key, bob_contact) = identity("Bob Okafor");
    let alice = peer(alice_key, &bob_contact, States::default()).await;
    let bob = peer(bob_key, &alice_contact, States::default()).await;
    alice
        .contact_lookup_probe
        .park_next(bob_contact.get_peer_id().as_bytes());
    alice.telepathy.start_session(&bob_contact).await;
    alice.contact_lookup_probe.wait_parked().await;

    let shutdown = timeout(BOUND, alice.telepathy.shutdown()).await;
    alice.contact_lookup_probe.release_parked();
    if shutdown.is_err() {
        alice.telepathy.shutdown().await;
    }
    bob.telepathy.shutdown().await;
    assert!(
        shutdown.is_ok(),
        "C2: shutdown() waited for the frontend to answer the dial worker's get_contact; \
         the lookup must be abandoned with the iteration"
    );
}

/// C3 (guard): a hang-up that lands while the call's output device is still
/// opening ends the call before the frontend hears of it. The frontend must
/// never get a Connected that no CallEnded follows.
#[tokio::test(flavor = "multi_thread")]
async fn frontend_events_hang_up_during_device_setup_never_emits_connected() {
    let (alice_key, alice_contact) = identity("Alice Nakamura");
    let (bob_key, bob_contact) = identity("Bob Okafor");
    let gate = OutputOpenGate::default();
    let frontend = StalledFrontend::new(vec![bob_contact.clone()]);
    let alice = stalled_client(
        &alice_key,
        &frontend,
        plain_host().with_output_open_gate(gate.clone()),
    )
    .await;
    let bob = peer(bob_key, &alice_contact, States::default()).await;
    bob.telepathy.start_session(&alice_contact).await;
    wait_for_session(&alice, &bob_contact, "alice").await;
    wait_for_session(&bob.telepathy, &alice_contact, "bob").await;
    bob.telepathy
        .start_call(&alice_contact)
        .await
        .expect("bob starts a call to alice");
    let entered = gate.clone();
    tokio::task::spawn_blocking(move || entered.wait_until_entered())
        .await
        .unwrap();

    // Alice hangs up while her output still opens. `end_call` returns after
    // its bound because the setup holds the slot until the device opens.
    assert_eq!(frontend.slot_state(), CallSlotState::ActiveDirect);
    alice.end_call().await;
    gate.release();
    eventually(
        || frontend.slot_state() == CallSlotState::Idle,
        || format!("alice's call never ended: slot {:?}", frontend.slot_state()),
    )
    .await;
    wait_for_slot_idle(&bob, "bob").await;
    let observed = frontend.states();
    alice.shutdown().await;
    bob.telepathy.shutdown().await;
    assert!(
        !observed
            .iter()
            .any(|state| matches!(state, CallState::Connected)),
        "C3: a hang-up during device setup must suppress Connected; observed {observed:?}"
    );
}

/// C4: a device failure during outgoing negotiation releases the pending slot
/// before the frontend is told the call ended, so it can place the next call.
#[tokio::test(flavor = "multi_thread")]
async fn frontend_events_outgoing_setup_failure_releases_slot_before_call_ended() {
    let (alice_key, alice_contact) = identity("Alice Nakamura");
    let (bob_key, bob_contact) = identity("Bob Okafor");
    let frontend = StalledFrontend::new(vec![bob_contact.clone()]);
    let alice = stalled_client(&alice_key, &frontend, plain_host()).await;
    let bob = peer(bob_key, &alice_contact, States::default()).await;
    bob.telepathy.start_session(&alice_contact).await;
    wait_for_session(&alice, &bob_contact, "alice").await;
    wait_for_session(&bob.telepathy, &alice_contact, "bob").await;

    alice
        .set_input_device(Some(STALE_INPUT_DEVICE_ID.to_owned()))
        .await;
    alice
        .start_call(&bob_contact)
        .await
        .expect("alice's start is accepted before negotiation fails");
    wait_for_call_ended_contains(&frontend.call_states, "Audio device error", false, "alice").await;
    let observed = frontend.slot_at_call_ended.lock().unwrap().clone();
    alice.shutdown().await;
    bob.telepathy.shutdown().await;
    assert_eq!(
        observed,
        vec![CallSlotState::Idle],
        "C4: CallEnded reached the frontend while the failed outgoing call still held the slot"
    );
}

/// C5: Bob floods chat while Alice's frontend answers none of it. The call ends
/// with FrontendUnresponsive on both sides, Alice's slot is idle, the core drops
/// the messages it was still holding, and the next call between them works.
#[tokio::test(flavor = "multi_thread")]
async fn frontend_events_chat_flood_ends_call_as_frontend_unresponsive() {
    let (alice_key, alice_contact) = identity("Alice Nakamura");
    let (bob_key, bob_contact) = identity("Bób Ødegård");
    let frontend = StalledFrontend::new(vec![bob_contact.clone()]);
    let _release = frontend.release.clone().drop_guard();
    let alice = stalled_client(&alice_key, &frontend, plain_host()).await;
    let bob_states = States::default();
    let bob = peer(bob_key, &alice_contact, bob_states.clone()).await;
    connect_call(
        &alice,
        &frontend,
        &bob,
        (&alice_contact, &bob_contact),
        &bob_states,
    )
    .await;

    frontend.park_chat();
    let mut sent = 0;
    for number in 1..=150 {
        let mut chat = bob.telepathy.build_chat(
            &alice_contact,
            format!("Lieferstatus Nr. {number}: unterwegs 🚚"),
            Vec::new(),
        );
        if bob.telepathy.send_chat(&mut chat).await.is_err() {
            break;
        }
        sent += 1;
    }
    timeout(BOUND, async {
        wait_for_call_ended_contains(
            &frontend.call_states,
            "The app stopped responding",
            false,
            "alice",
        )
        .await;
        wait_for_call_ended_contains(&bob_states, "The other app stopped responding", true, "bob")
            .await;
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "C5: a chat flood the frontend never answers must end the call as \
             FrontendUnresponsive on both sides; bob sent {sent}, alice was invoked for {}, \
             alice observed {:?}, bob observed {:?}",
            frontend.chats.load(Relaxed),
            frontend.states(),
            call_state_snapshot(&bob_states)
        )
    });
    assert_eq!(frontend.slot_state(), CallSlotState::Idle);
    wait_for_slot_idle(&bob, "bob").await;

    // The frontend never answers, so nothing else would free these messages.
    eventually(
        || frontend.unanswered_chats.load(Relaxed) == 0,
        || {
            format!(
                "the ended call left {} unanswered chat messages in memory",
                frontend.unanswered_chats.load(Relaxed)
            )
        },
    )
    .await;

    // A new call has a backlog of its own.
    frontend.call_states.lock().unwrap().clear();
    bob_states.lock().unwrap().clear();
    alice
        .start_call(&bob_contact)
        .await
        .expect("alice calls bob again");
    wait_for_connected(&frontend.call_states, "alice again").await;
    wait_for_connected(&bob_states, "bob again").await;
    alice.end_call().await;
    assert_eq!(frontend.slot_state(), CallSlotState::Idle);
    frontend.release.cancel();
    alice.shutdown().await;
    bob.telepathy.shutdown().await;
}
