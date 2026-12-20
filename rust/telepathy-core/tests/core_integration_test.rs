#![cfg(feature = "integration-testing")]
// Rust 1.99 overflows the default limit of 128 while computing the layout of
// the deeply nested call and session futures.
#![recursion_limit = "256"]

#[path = "core_integration_test/audio_streams.rs"]
mod audio_streams;
#[path = "core_integration_test/call_end_copy.rs"]
mod call_end_copy;
#[path = "core_integration_test/call_lifecycle.rs"]
mod call_lifecycle;
#[path = "core_integration_test/common.rs"]
mod common;
#[path = "core_integration_test/device_failures.rs"]
mod device_failures;
#[path = "core_integration_test/identity_switch.rs"]
mod identity_switch;
#[cfg(not(target_family = "wasm"))]
#[path = "core_integration_test/peer_crypto.rs"]
mod peer_crypto;
#[path = "core_integration_test/race_call_negotiation.rs"]
mod race_call_negotiation;
#[path = "core_integration_test/race_manager_dials.rs"]
mod race_manager_dials;
#[path = "core_integration_test/race_protocol_transport.rs"]
mod race_protocol_transport;
#[path = "core_integration_test/race_room_controller.rs"]
mod race_room_controller;
#[path = "core_integration_test/race_session_collision.rs"]
mod race_session_collision;
#[path = "core_integration_test/race_state_lifecycle.rs"]
mod race_state_lifecycle;
#[path = "core_integration_test/race_video_transport.rs"]
mod race_video_transport;
#[path = "core_integration_test/room_lifecycle.rs"]
mod room_lifecycle;
#[path = "core_integration_test/runtime_readiness.rs"]
mod runtime_readiness;
#[path = "core_integration_test/session_lifecycle.rs"]
mod session_lifecycle;
#[path = "core_integration_test/video_sessions.rs"]
mod video_sessions;
