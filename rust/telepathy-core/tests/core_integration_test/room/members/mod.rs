mod crossed_offers;
mod dialing;
mod disconnects;
mod limit;
mod pending_dials;
mod rejoined_leg;
mod rejoining;
mod replaced_session;
mod session_handoff;
mod statistics;
mod unsaved_member;

use crate::harness::{
    ClientHarness, DEFAULT_SAMPLE_RATE, build_client, init_test_tracing, shared_relay_map,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::CodecConfig;

/// A client and the member list of a room with `size` members including it.
async fn client_and_room_of(
    size: usize,
) -> (
    ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    Vec<String>,
) {
    init_test_tracing();
    let identity = SecretKey::generate();
    let mut members = vec![identity.public().to_string()];
    members.extend((1..size).map(|_| SecretKey::generate().public().to_string()));
    let client = build_client(
        shared_relay_map(),
        identity,
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    (client, members)
}
