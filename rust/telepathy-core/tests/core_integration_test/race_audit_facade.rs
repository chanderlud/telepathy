//! 2026-12-18 network race audit, facade scope: defects in flows that cross
//! owner boundaries through `TelepathyHandle`, where no single owner sees the
//! whole sequence.
//!
//! See docs/findings/2026-12-18-network-race-audit/facade.md for the findings
//! these tests recreate. Every test here FAILS on the current code.

use super::common::{
    DEFAULT_SAMPLE_RATE, ManagerLifecycle, build_client, build_client_with_options,
    call_state_snapshot, init_test_tracing, shared_address_lookup, shared_relay_map,
    wait_for_connected, wait_for_sessions,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::internal::call::slot::CallSlotState;
use telepathy_core::internal::callbacks::MockCoreCallbacks;
use telepathy_core::internal::error::{Error, ErrorKind};
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{CallState, CodecConfig, Contact, NetworkConfig, ScreenshareConfig};
use tokio::time::{sleep, timeout};

/// Polls the call-state transcript for a `CallEnded` at or after `after`.
/// Bounded, so a terminal event that the backend emits is found
/// deterministically and a missing one costs only the poll window.
async fn call_ended_after(
    call_states: &Arc<Mutex<Vec<CallState>>>,
    after: usize,
) -> Option<(usize, String, bool)> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let states = call_state_snapshot(call_states);
        let found = states
            .iter()
            .skip(after)
            .position(|state| matches!(state, CallState::CallEnded(..)));
        if let Some(offset) = found {
            let CallState::CallEnded(reason, by_remote) = &states[after + offset] else {
                unreachable!("position matched CallEnded");
            };
            return Some((after + offset, reason.clone(), *by_remote));
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        sleep(Duration::from_millis(25)).await;
    }
}

/// Index of the first `Connected` observation in the transcript.
fn connected_index(call_states: &Arc<Mutex<Vec<CallState>>>, label: &str) -> usize {
    call_state_snapshot(call_states)
        .iter()
        .position(|state| matches!(state, CallState::Connected))
        .unwrap_or_else(|| panic!("{label} transcript must contain the Connected observation"))
}

/// Finding `facade-1`: removing a contact replaces the whole desired runtime
/// (`RuntimeIntent::remove_desired_contact_infallible` advances the revision),
/// which cancels the manager iteration and tears down every session, including
/// the one carrying a call with a different peer.
///
/// The contact editor only locks deletion of the call target
/// (`ContactWidgetState::_isCallTarget`), so deleting any other contact while a
/// call is connected is a supported user action.
///
/// Interleaving forced by the test:
/// 1. A saves the bystander C (offline) and is in a connected call with B.
/// 2. A deletes C through the same entry point the editor uses:
///    `stop_session(C)`, then waits for the replacement runtime to be applied.
/// 3. The test requires no `CallEnded` on either side and the slot still
///    `ActiveDirect`.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_facade_removing_bystander_contact_ends_active_call() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("client-a".to_string(), key_a.public().to_string())
        .expect("contact a invalid");
    let contact_b = Contact::new("client-b".to_string(), key_b.public().to_string())
        .expect("contact b invalid");
    let contact_c = Contact::new(
        "client-c".to_string(),
        SecretKey::generate().public().to_string(),
    )
    .expect("contact c invalid");

    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));

    // Any number of manager cycles is accepted: today the removal replaces the
    // runtime (two cycles); a fix that keeps the call must not depend on whether
    // the manager restarts.
    let mut client_a = build_client_with_options(
        relay_map,
        key_a,
        vec![contact_b.clone(), contact_c.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_a.clone(),
        None,
        ManagerLifecycle::Restartable,
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        call_states_b.clone(),
    )
    .await;

    client_a.telepathy.start_session(&contact_b).await;
    client_a.telepathy.start_session(&contact_c).await;
    client_b.telepathy.start_session(&contact_a).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;

    client_a
        .telepathy
        .start_call(&contact_b)
        .await
        .expect("client a should start the outgoing call");
    wait_for_connected(&call_states_a, "client a").await;
    wait_for_connected(&call_states_b, "client b").await;
    let after_connected_a = connected_index(&call_states_a, "client a") + 1;
    let after_connected_b = connected_index(&call_states_b, "client b") + 1;

    // Delete the bystander through the "contact deleted" entry point and wait
    // for the replacement runtime to be applied: by then the superseded
    // iteration has joined its workers, so a torn-down call is already terminal.
    client_a.stop_session_and_wait_for_runtime(&contact_c).await;

    let ended_a = call_ended_after(&call_states_a, after_connected_a).await;
    let ended_b = call_ended_after(&call_states_b, after_connected_b).await;
    let slot = client_a
        .telepathy
        .call_slot()
        .snapshot()
        .expect("call slot snapshot should succeed");

    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;

    assert!(
        ended_a.is_none() && ended_b.is_none() && slot.state == CallSlotState::ActiveDirect,
        "BUG facade-1: deleting bystander contact C ended the active call with B; expected the call to stay connected: client_a={ended_a:?} client_b={ended_b:?} slot={slot:?}"
    );
}

/// Finding `facade-2` (the `restart_manager` surface is `runtime-1`,
/// reproduced in `race_audit_runtime.rs`): `PreparedIdentitySwitch::commit`
/// waits for its revision with no bound either. While it waits it keeps the
/// session gate and the `IdentitySwitch` call-slot lease, so on a handle whose
/// manager is not running every session start waits on the gate and every call
/// fails with `CallAlreadyActive` for as long as the frontend awaits commit.
///
/// Interleaving forced by the test:
/// 1. A fresh handle gets an identity; its manager is never started.
/// 2. Commit must refuse promptly and release the call slot and session gate.
#[tokio::test(flavor = "multi_thread")]
async fn race_audit_facade_identity_switch_commit_before_first_start_never_returns() {
    init_test_tracing();
    let network_config = NetworkConfig::mock(
        0,
        shared_relay_map(),
        None,
        None,
        None,
        Some(shared_address_lookup().clone()),
    );
    let handle: TelepathyHandle<MockCoreCallbacks, MockAudioHost<MockAudioInput, MockAudioOutput>> =
        TelepathyHandle::new(
            MockAudioHost::new(
                MockAudioInput::default(),
                DEFAULT_SAMPLE_RATE,
                MockAudioOutput,
                DEFAULT_SAMPLE_RATE,
            ),
            &network_config,
            &ScreenshareConfig::default(),
            &Overlay::default(),
            &CodecConfig::new(true, true, 5.0),
            // The manager never starts, so no callback may be invoked.
            MockCoreCallbacks::new(),
        );
    handle
        .set_identity(&SecretKey::generate().to_bytes())
        .await
        .expect("configure identity");
    let prepared = handle
        .prepare_identity_switch(SecretKey::generate().to_bytes(), Vec::new())
        .await
        .expect("prepare the identity switch");

    let not_ready = Error::from(ErrorKind::RuntimeNotReady).to_string();
    let error = timeout(Duration::from_secs(5), prepared.commit())
        .await
        .expect("BUG facade-2: commit before first start did not return within 5 s")
        .expect_err("BUG facade-2: commit before first start must refuse the switch");
    assert_eq!(error.to_string(), not_ready);
    assert_eq!(handle.call_slot().current(), CallSlotState::Idle);

    let contact = Contact::new(
        "Clara Ito".into(),
        SecretKey::generate().public().to_string(),
    )
    .expect("valid contact");
    let error = timeout(Duration::from_secs(2), handle.try_start_session(&contact))
        .await
        .expect("session start must fail promptly after the refused switch")
        .expect_err("session start requires a running manager");
    assert_eq!(error.to_string(), not_ready);

    // Preparing again acquires the same session gate and slot.
    let prepared = timeout(
        Duration::from_secs(2),
        handle.prepare_identity_switch(SecretKey::generate().to_bytes(), vec![contact]),
    )
    .await
    .expect("the refused switch must release the session gate")
    .expect("the refused switch must release the call slot");
    drop(prepared);
    handle.shutdown().await;
}
