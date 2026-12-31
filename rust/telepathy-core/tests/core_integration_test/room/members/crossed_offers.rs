use crate::harness::{
    ClientHarness, DEFAULT_SAMPLE_RATE, build_client, call_state_snapshot, init_test_tracing,
    room_join_count, shared_relay_map, wait_for_sessions,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::call::slot::CallSlotState;
use telepathy_core::types::{CallState, CodecConfig, Contact};
use tokio::time::sleep;

/// Each round shifts the second offer by another 500 microseconds.
const CROSSING_ROUNDS: u64 = 12;

/// Two real apps with a live session. A sorts first, so it yields when offers cross.
struct TwoApps {
    a: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    b: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    contact_a: Contact,
    contact_b: Contact,
    states_a: Arc<Mutex<Vec<CallState>>>,
    states_b: Arc<Mutex<Vec<CallState>>>,
}

impl TwoApps {
    async fn connected() -> Self {
        init_test_tracing();
        let (key_a, key_b) = loop {
            let keys = (SecretKey::generate(), SecretKey::generate());
            if keys.0.public() < keys.1.public() {
                break keys;
            }
        };
        let contact_a = Contact::new("Amara Okafor".into(), key_a.public().to_string()).unwrap();
        let contact_b = Contact::new("Björn Åkesson".into(), key_b.public().to_string()).unwrap();
        let states_a = Arc::new(Mutex::new(Vec::new()));
        let states_b = Arc::new(Mutex::new(Vec::new()));
        let host = || {
            MockAudioHost::new(
                MockAudioInput::default(),
                DEFAULT_SAMPLE_RATE,
                MockAudioOutput,
                DEFAULT_SAMPLE_RATE,
            )
        };
        let codec_config = CodecConfig::new(true, true, 5.0);
        let a = build_client(
            shared_relay_map(),
            key_a,
            vec![contact_b.clone()],
            &codec_config,
            host(),
            states_a.clone(),
        )
        .await;
        let b = build_client(
            shared_relay_map(),
            key_b,
            vec![contact_a.clone()],
            &codec_config,
            host(),
            states_b.clone(),
        )
        .await;
        a.telepathy.start_session(&contact_b).await;
        wait_for_sessions(&a, &contact_b, &b, &contact_a).await;
        Self {
            a,
            b,
            contact_a,
            contact_b,
            states_a,
            states_b,
        }
    }

    fn slots(&self) -> (CallSlotState, CallSlotState) {
        (
            self.a.telepathy.call_slot().snapshot().state,
            self.b.telepathy.call_slot().snapshot().state,
        )
    }

    /// Ends whatever the round started on both sides.
    async fn end_round(&self) {
        tokio::join!(self.a.telepathy.end_call(), self.b.telepathy.end_call());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while self.slots() != (CallSlotState::Idle, CallSlotState::Idle) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the round never ended: {:?}",
                self.slots()
            );
            sleep(Duration::from_millis(20)).await;
        }
        sleep(Duration::from_millis(50)).await;
        self.states_a.lock().unwrap().clear();
        self.states_b.lock().unwrap().clear();
    }

    async fn shut_down(self) {
        self.a.telepathy.shutdown().await;
        self.b.telepathy.shutdown().await;
    }
}

/// SESS-03 with two real apps: A joins a room with B while B calls A.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_real_apps_agree_on_the_kind_of_a_crossed_call() {
    let apps = TwoApps::connected().await;
    let peer_a = apps.contact_a.get_peer_id().to_string();
    let peer_b = apps.contact_b.get_peer_id().to_string();
    let members = vec![peer_a.clone(), peer_b.clone()];
    let mut mixed = Vec::new();
    for round in 0..CROSSING_ROUNDS {
        let offset = Duration::from_micros(500 * round);
        let (joined, called) = tokio::join!(apps.a.telepathy.join_room(members.clone()), async {
            sleep(offset).await;
            apps.b.telepathy.start_call(&apps.contact_a).await
        });
        sleep(Duration::from_millis(300)).await;
        let slots = apps.slots();
        let states_a = call_state_snapshot(&apps.states_a);
        let states_b = call_state_snapshot(&apps.states_b);
        if joined.is_ok()
            && called.is_ok()
            && slots == (CallSlotState::RoomCall, CallSlotState::ActiveDirect)
            && room_join_count(&states_a, &peer_b) > 0
        {
            mixed.push((offset, states_a, states_b));
        }
        apps.end_round().await;
    }
    apps.shut_down().await;
    assert!(
        mixed.is_empty(),
        "A was in a room with B while B was in a direct call with A: {mixed:?}"
    );
}

/// SESS-03 with two real apps: each joins a different room that lists both of them.
#[tokio::test(flavor = "multi_thread")]
async fn sess_03_real_apps_in_different_rooms_do_not_join_each_other() {
    let apps = TwoApps::connected().await;
    let peer_a = apps.contact_a.get_peer_id().to_string();
    let peer_b = apps.contact_b.get_peer_id().to_string();
    let third = SecretKey::generate().public().to_string();
    let room_a = vec![peer_a.clone(), peer_b.clone()];
    let room_b = vec![peer_a.clone(), peer_b.clone(), third];
    let mut mixed = Vec::new();
    for round in 0..CROSSING_ROUNDS {
        let offset = Duration::from_micros(500 * round);
        let (joined_a, joined_b) =
            tokio::join!(apps.a.telepathy.join_room(room_a.clone()), async {
                sleep(offset).await;
                apps.b.telepathy.join_room(room_b.clone()).await
            });
        joined_a.unwrap();
        joined_b.unwrap();
        sleep(Duration::from_millis(300)).await;
        let a_saw_b = room_join_count(&call_state_snapshot(&apps.states_a), &peer_b);
        let b_saw_a = room_join_count(&call_state_snapshot(&apps.states_b), &peer_a);
        if a_saw_b + b_saw_a > 0 {
            mixed.push((offset, a_saw_b, b_saw_a));
        }
        apps.end_round().await;
    }
    apps.shut_down().await;
    assert!(
        mixed.is_empty(),
        "members of two different rooms joined each other: {mixed:?}"
    );
}
