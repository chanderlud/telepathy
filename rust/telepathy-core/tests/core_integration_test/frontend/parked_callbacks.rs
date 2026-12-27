//! A frontend that stops answering a callback holds no backend resource. The findings are
//! in docs/findings/2026-12-18-network-race-audit/ (call-video.md, call-video-2.md,
//! room-media.md and session.md).

use crate::common::{
    CallbackCapturingAudioHost, CallbackSpec, ClientHarness, DEFAULT_SAMPLE_RATE, Observe,
    PendingAcceptProbe, StreamErrorProbe, TwoClientShutdownGuard, assert_call_slot_idle,
    build_client, build_client_with, build_client_with_accept_probe, call_state_snapshot,
    init_test_tracing, observe, shared_relay_map, wait_for_connected, wait_for_log_line,
    wait_for_sessions, wait_for_slot_idle,
};
use crate::signals::Gate;
use iroh::SecretKey;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::types::Contact;
use telepathy_core::types::{CallState, CodecConfig};
use tokio::time::timeout;

#[derive(Clone, Copy)]
enum ParkedCallback {
    Statistics,
    MessageReceived,
}

#[derive(Clone)]
struct CallbackPark {
    callback: ParkedCallback,
    armed: Arc<AtomicBool>,
    gate: Gate,
}

impl CallbackPark {
    fn new(callback: ParkedCallback) -> Self {
        Self {
            callback,
            armed: Arc::default(),
            gate: Gate::default(),
        }
    }

    fn arm(&self) {
        self.armed.store(true, Relaxed);
    }

    fn hook<A>(&self) -> Observe<A> {
        let park = self.clone();
        observe(move |_| {
            let park = park.clone();
            Box::pin(async move {
                if park.armed.load(Relaxed) {
                    park.gate.pass().await;
                }
            })
        })
    }

    fn spec(&self) -> CallbackSpec {
        match self.callback {
            ParkedCallback::Statistics => CallbackSpec {
                statistics: Some(self.hook()),
                ..Default::default()
            },
            ParkedCallback::MessageReceived => CallbackSpec {
                message_received: Some(self.hook()),
                ..Default::default()
            },
        }
    }
}

struct ReleaseOnDrop(CallbackPark);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.0.gate.release();
    }
}

/// A call in which Alice's frontend is parked inside `message_received`.
struct ParkedChatCall {
    client_a: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    client_b: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    contact_a: Contact,
    contact_b: Contact,
    call_states_a: Arc<Mutex<Vec<CallState>>>,
    park_a: CallbackPark,
    shutdown_done: bool,
}

impl Drop for ParkedChatCall {
    fn drop(&mut self) {
        self.park_a.gate.release();
        if self.shutdown_done {
            return;
        }
        let a = &self.client_a;
        let b = &self.client_b;
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                a.telepathy.shutdown().await;
                b.telepathy.shutdown().await;
            })
        });
    }
}

impl ParkedChatCall {
    async fn enter(label: &str) -> Self {
        let relay_map = shared_relay_map();
        let codec_config = CodecConfig::new(true, true, 5.0);
        let key_a = SecretKey::generate();
        let key_b = SecretKey::generate();
        let contact_a = Contact::new(
            format!("audit-video2-a-{label}"),
            key_a.public().to_string(),
        )
        .expect("contact a invalid");
        let contact_b = Contact::new(
            format!("audit-video2-b-{label}"),
            key_b.public().to_string(),
        )
        .expect("contact b invalid");

        let call_states_a = Arc::new(Mutex::new(Vec::new()));
        let call_states_b = Arc::new(Mutex::new(Vec::new()));
        let accept_probe_b = PendingAcceptProbe::default();
        let park_a = CallbackPark::new(ParkedCallback::MessageReceived);

        let client_a = build_client_with(
            relay_map,
            key_a,
            vec![contact_b.clone()],
            &codec_config,
            mock_host(),
            call_states_a.clone(),
            park_a.spec(),
        )
        .await;
        let client_b = build_client_with_accept_probe(
            relay_map,
            key_b,
            vec![contact_a.clone()],
            &codec_config,
            mock_host(),
            call_states_b.clone(),
            accept_probe_b.clone(),
        )
        .await;
        let call = Self {
            client_a,
            client_b,
            contact_a,
            contact_b,
            call_states_a,
            park_a,
            shutdown_done: false,
        };

        call.client_a.telepathy.start_session(&call.contact_b).await;
        wait_for_sessions(
            &call.client_a,
            &call.contact_b,
            &call.client_b,
            &call.contact_a,
        )
        .await;

        call.client_a
            .telepathy
            .start_call(&call.contact_b)
            .await
            .expect("alice starts the call");
        accept_probe_b.wait_opened().await;
        accept_probe_b.accept();
        wait_for_connected(&call.call_states_a, "alice connects").await;
        wait_for_connected(&call_states_b, "bob connects").await;

        call.park_a.arm();
        let mut chat =
            call.client_b
                .telepathy
                .build_chat(&call.contact_a, "stats?".to_string(), Vec::new());
        call.client_b
            .telepathy
            .send_chat(&mut chat)
            .await
            .expect("bob queues the chat line for the active call");
        tokio::time::timeout(Duration::from_secs(10), call.park_a.gate.wait_entered())
            .await
            .expect("alice's controller parks inside `message_received` once armed");
        call
    }

    fn finish(mut self) {
        self.shutdown_done = true;
        self.park_a.gate.release();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                self.client_a.telepathy.shutdown().await;
                self.client_b.telepathy.shutdown().await;
            })
        });
    }

    fn states_a(&self) -> Vec<CallState> {
        call_state_snapshot(&self.call_states_a)
    }

    fn slot_a(&self) -> CallSlotState {
        self.client_a.telepathy.call_slot().snapshot().state
    }

    async fn wait_for_slot_idle_a(&self, who: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let state = self.slot_a();
            if state == CallSlotState::Idle {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "call-video-2-1: {who}'s call slot must be released after the hang-up; slot {state:?}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

fn mock_host() -> MockAudioHost<MockAudioInput, MockAudioOutput> {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

fn is_call_ended(state: &CallState) -> bool {
    matches!(state, CallState::CallEnded(..))
}

#[tokio::test(flavor = "multi_thread")]
async fn race_audit_call_video_parked_statistics_post_pins_call_teardown() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("audit-video-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("audit-video-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let accept_probe_b = PendingAcceptProbe::default();
    let park_a = CallbackPark::new(ParkedCallback::Statistics);

    let client_a = build_client_with(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        call_states_a.clone(),
        park_a.spec(),
    )
    .await;
    let client_b = build_client_with_accept_probe(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        call_states_b.clone(),
        accept_probe_b.clone(),
    )
    .await;
    let shutdown_guard = TwoClientShutdownGuard {
        a: &client_a,
        b: &client_b,
        dropped: AtomicBool::new(false),
    };
    // Declared after the shutdown guard so it drops first on unwind.
    let _release_park_on_unwind = ReleaseOnDrop(park_a.clone());

    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("alice starts the call");
    accept_probe_b.wait_opened().await;
    accept_probe_b.accept();
    wait_for_connected(&call_states_a, "alice connects").await;
    wait_for_connected(&call_states_b, "bob connects").await;

    park_a.arm();
    tokio::time::timeout(Duration::from_secs(10), park_a.gate.wait_entered())
        .await
        .expect("alice's statistics collector parks inside `post` once armed");

    client_b.telepathy.end_call().await;
    wait_for_log_line(
        &["call_controller_result"],
        "alice's call controller exits on bob's goodbye",
    )
    .await;

    let window = Duration::from_secs(3);
    let deadline = tokio::time::Instant::now() + window;
    loop {
        if call_state_snapshot(&call_states_a)
            .iter()
            .any(is_call_ended)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "call-video-1: alice must observe CallEnded after bob hung up even while her +             frontend stops answering statistics posts; observed {:?}, slot {:?}",
            call_state_snapshot(&call_states_a),
            client_a.telepathy.call_slot().snapshot().state
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_call_slot_idle_after_teardown(&client_a).await;

    shutdown_guard.disarm();
    drop(shutdown_guard);
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}

async fn assert_call_slot_idle_after_teardown(
    client: &ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let state = client.telepathy.call_slot().snapshot().state;
        if state == CallSlotState::Idle {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "call-video-1: the call slot must be released after the remote hang-up even while \
             the frontend stops answering statistics posts; slot {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn race_audit_call_video_parked_message_received_pins_call_controller() {
    init_test_tracing();
    let call = ParkedChatCall::enter("remote-hangup").await;

    // Bob's `end_call` returns once his slot is released, so his `Goodbye` was written.
    tokio::time::timeout(Duration::from_secs(10), call.client_b.telepathy.end_call())
        .await
        .expect("bob's hang-up returns once his slot is released");

    let window = Duration::from_secs(3);
    let deadline = tokio::time::Instant::now() + window;
    loop {
        if call.states_a().iter().any(is_call_ended) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "call-video-2-1: alice must observe CallEnded after bob hung up even while her \
             frontend stops answering message_received; observed {:?}, slot {:?}",
            call.states_a(),
            call.slot_a()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    call.wait_for_slot_idle_a("alice").await;

    call.finish();
}

/// `end_call` returns after `END_CALL_SLOT_RELEASE_TIMEOUT` even while the slot is held,
/// so the test has to check the slot.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_call_video_parked_message_received_pins_end_call() {
    init_test_tracing();
    let call = ParkedChatCall::enter("local-hangup").await;

    tokio::time::timeout(Duration::from_secs(20), call.client_a.telepathy.end_call())
        .await
        .expect("alice's end_call returns (bounded by END_CALL_SLOT_RELEASE_TIMEOUT)");

    call.wait_for_slot_idle_a("alice").await;

    call.finish();
}

#[tokio::test(flavor = "multi_thread")]
async fn race_audit_room_media_shutdown_pinned_by_parked_room_call_ended() {
    init_test_tracing();
    let call_states = Arc::new(Mutex::new(Vec::new()));
    let call_ended_gate = Gate::default();
    let host = CallbackCapturingAudioHost::new(StreamErrorProbe::new(), StreamErrorProbe::new());
    host.panic_input.store(true, Ordering::Relaxed);
    let client = Arc::new(
        build_client_with(
            shared_relay_map(),
            SecretKey::generate(),
            vec![],
            &CodecConfig::new(true, true, 5.0),
            host,
            call_states.clone(),
            CallbackSpec {
                call_ended_gate: Some(call_ended_gate.clone()),
                ..Default::default()
            },
        )
        .await,
    );

    timeout(Duration::from_secs(15), client.telepathy.join_room(vec![]))
        .await
        .expect("join_room must return while CallEnded is parked")
        .expect("join_room result");
    timeout(Duration::from_secs(15), call_ended_gate.wait_entered())
        .await
        .expect("the controller must reach its terminal CallEnded delivery");

    wait_for_slot_idle(&client, "none").await;
    assert!(
        client.telepathy.current_room_generation().await.is_none(),
        "precondition: the room generation must already be cleared"
    );

    let shutdown = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.telepathy.shutdown().await })
    };
    let outcome = timeout(Duration::from_secs(8), shutdown).await;
    let pinned = outcome.is_err();
    // Let the parked callback finish so the test can tear down either way.
    call_ended_gate.release();
    if let Ok(joined) = outcome {
        let _ = joined;
    }
    assert!(
        !pinned,
        "room-media-1: shutdown() must complete while a room controller is parked in its \
         terminal CallEnded delivery (slot already Idle and room generation cleared); \
         observed: shutdown still pending after 8 s until the callback was released"
    );
    // The harness records a parked callback only once it is released and the
    // delivery task resumes, so wait (bounded) for the record to show up.
    let recorded = timeout(Duration::from_secs(5), async {
        loop {
            if call_state_snapshot(&call_states)
                .iter()
                .any(|state| matches!(state, CallState::CallEnded(_, _)))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        recorded.is_ok(),
        "sanity: the parked observation was the terminal CallEnded; states={:?}",
        call_state_snapshot(&call_states)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn race_audit_session_shutdown_waits_for_parked_call_ended_callback() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("audit-shutdown-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("audit-shutdown-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let peer_b = contact_b.get_peer_id();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let call_ended_gate_a = Gate::default();

    let client_a = build_client_with(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        mock_host(),
        call_states_a.clone(),
        CallbackSpec {
            call_ended_gate: Some(call_ended_gate_a.clone()),
            ..Default::default()
        },
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        call_states_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client_a starts the call");
    wait_for_connected(&call_states_a, "audit shutdown: caller connected").await;

    tokio::time::timeout(Duration::from_secs(15), client_b.telepathy.end_call())
        .await
        .expect("client_b end_call returns");
    tokio::time::timeout(Duration::from_secs(15), call_ended_gate_a.wait_entered())
        .await
        .expect("client_a must reach the parked CallEnded callback");
    wait_for_slot_idle(&client_a, &peer_b.to_string()).await;
    assert_call_slot_idle(
        &client_a,
        "precondition: the slot is released while the CallEnded callback is parked",
    );

    let shutdown_a = client_a.telepathy.shutdown();
    tokio::pin!(shutdown_a);
    let completed_within_bound = tokio::time::timeout(Duration::from_secs(5), &mut shutdown_a)
        .await
        .is_ok();
    // Let the parked callback go so a pinned shutdown can finish for cleanup
    // (a future that already completed must not be polled again).
    call_ended_gate_a.release();
    let completed_after_release = if completed_within_bound {
        None
    } else {
        Some(
            tokio::time::timeout(Duration::from_secs(15), &mut shutdown_a)
                .await
                .is_ok(),
        )
    };
    client_b.telepathy.shutdown().await;

    assert!(
        completed_within_bound,
        "session-3: shutdown() waited on the parked CallEnded callback instead of completing \
         (the manager drain joins session workers, and the worker delivers call_state inline); \
         shutdown must not depend on the frontend answering; it did complete after the callback \
         was released: {completed_after_release:?}"
    );
}
