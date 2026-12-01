//! Race-hunt reproductions: session_collision scope.
//! See docs/findings/2026-12-01-core-race-hunt/session_collision.md

use super::common::{
    DEFAULT_SAMPLE_RATE, ManagerLifecycle, build_client, build_client_with_options,
    init_test_tracing, shared_relay_map, wait_for_active_transport, wait_for_log_line,
    wait_for_sessions,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::CodecConfig;
use telepathy_core::types::Contact;

const RESTART_BUDGET: Duration = Duration::from_secs(8);
const CLEANUP_BUDGET: Duration = Duration::from_secs(15);

fn mock_host() -> MockAudioHost<MockAudioInput, MockAudioOutput> {
    MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    )
}

fn contact(nickname: &str, key: &SecretKey) -> Contact {
    Contact::new(nickname.to_string(), key.public().to_string()).expect("contact invalid")
}

/// Finding **session_collision-1**: an incoming connection that completed its
/// handshake while a manager iteration was live, but whose `get_contact` lookup
/// was still pending when that iteration was cancelled, is published as a live
/// session *after* the iteration's teardown has already drained
/// `session_states`.
///
/// Mechanism: `accept_incoming_session` races `iteration_cancellation` only
/// while awaiting the QUIC handshake. Every await after it (`get_contact`, the
/// second `get_contact` inside `initialize_session`, the `session_states.write()`
/// acquisition) runs with no re-validation, and `initialize_session` inserts the
/// new `SessionState` whenever the map holds no entry for the peer — exactly the
/// state `reset_sessions` leaves behind. The manager teardown then blocks in
/// `for handle in handles { handle.await }` on the accept task, which is now
/// running a `session_outer` that nothing will ever tear down.
///
/// Interleaving forced by the test (A = restart target, B = existing peer, C =
/// the incoming caller):
/// 1. A dials B; A and B hold a live session.
/// 2. A's `ContactLookupProbe` parks the first `get_contact` for C — the lookup
///    `accept_incoming_session` performs right after the handshake — so C's dial
///    completes and the accept task is frozen inside the old iteration. C must be
///    a contact A knows (otherwise the lookup yields `None` and the connection is
///    closed as `unknown_peer_connected`, which is the correct path); A never
///    dials C because the desired runtime only grows through `start_session`.
/// 3. A calls `restart_manager()`. The old iteration's teardown drains
///    `session_states` and tears down A's session with B; the test waits for that
///    session's `session_cleaned_up` log line, which is emitted strictly after the
///    drain.
/// 4. The park is released; the accept task resumes and publishes a session for C
///    on the old endpoint.
///
/// Fails on current code: `restart_manager()` never completes — the assertion
/// `restart_manager must complete once the parked accept resumes` fails after
/// the bounded wait, with the ghost session for C present in A's session map.
///
/// Fix direction: thread the iteration cancellation into `initialize_session`
/// (or re-check `iteration_cancellation` / `stop_manager` after each await in
/// `accept_incoming_session`, before publishing) and close the connection instead
/// of installing a session when the iteration is no longer current.
#[tokio::test(flavor = "multi_thread")]
async fn race_session_collision_incoming_accept_publishes_ghost_session_after_iteration_cancel() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let key_c = SecretKey::generate();
    let contact_a = contact("collision-restart-a", &key_a);
    let contact_b = contact("collision-restart-b", &key_b);
    let contact_c = contact("collision-restart-c", &key_c);
    let peer_b = contact_b.get_peer_id();
    let peer_c = contact_c.get_peer_id();

    let client_a = build_client_with_options(
        relay_map,
        key_a,
        // Both B and C are contacts A knows, so `get_contact` resolves for
        // either; A only ever dials B (`start_session` below).
        vec![contact_b.clone(), contact_c.clone()],
        &codec_config,
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
        None,
        ManagerLifecycle::Restartable,
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let client_c = build_client(
        relay_map,
        key_c,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    // 1. A and B hold a live, fully running session (single dial, no glare).
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_active_transport(&client_a, "client_a before restart").await;
    let b_session_on_a = client_a
        .telepathy
        .inner
        .session_states
        .read()
        .await
        .get(&peer_b)
        .map(|state| state.id())
        .expect("client_a should hold the session for client_b");

    // 2. C dials A. A's accept task completes the QUIC handshake and then parks
    //    inside the contact lookup, still inside the live iteration.
    client_a.contact_lookup_probe.park_next(peer_c.as_bytes());
    client_c.telepathy.start_session(&contact_a).await;
    client_a.contact_lookup_probe.wait_parked().await;
    assert!(
        client_a
            .telepathy
            .inner
            .session_states
            .read()
            .await
            .get(&peer_c)
            .is_none(),
        "precondition: the parked accept must not have published a session yet"
    );

    // 3. Restart A's manager while the accept task is parked. The old iteration's
    //    teardown drains the session map and then tears down the drained sessions,
    //    so B's `session_cleaned_up` line is a deterministic marker that the drain
    //    has already happened.
    let restart = tokio::time::timeout(RESTART_BUDGET, client_a.telepathy.restart_manager());
    tokio::pin!(restart);
    let b_session_log = b_session_on_a.to_string();
    let drained_markers = ["session_cleaned_up", b_session_log.as_str()];
    tokio::select! {
        biased;
        _ = wait_for_log_line(
            &drained_markers,
            "client_a's iteration teardown must drain the map and tear down its session with client_b",
        ) => {}
        _ = &mut restart => {}
    }

    // 4. Let the parked accept resume. It must observe the cancelled iteration and
    //    drop the connection; the restart then completes.
    client_a.contact_lookup_probe.release_parked();
    let restart_completed = matches!(restart.await, Ok(Ok(())));
    let ghost_session_on_a = client_a
        .telepathy
        .inner
        .session_states
        .read()
        .await
        .get(&peer_c)
        .map(|state| state.id());

    // Cleanup before asserting so the mocks' lifecycle expectations are met even on
    // the failing path.
    let _ = tokio::time::timeout(CLEANUP_BUDGET, client_c.telepathy.shutdown()).await;
    let cleanup_a = tokio::time::timeout(CLEANUP_BUDGET, client_a.telepathy.shutdown()).await;
    let _ = tokio::time::timeout(CLEANUP_BUDGET, client_b.telepathy.shutdown()).await;

    assert!(
        restart_completed,
        "restart_manager must complete once the parked accept resumes; the accept task \
         may not publish a session on a cancelled manager iteration (ghost session for \
         client_c still in client_a's map: {ghost_session_on_a:?})"
    );
    assert!(
        ghost_session_on_a.is_none(),
        "no session for client_c may survive the cancelled iteration; found {ghost_session_on_a:?}"
    );
    assert!(
        cleanup_a.is_ok(),
        "client_a shutdown must complete after the restart"
    );
}

/// Finding **session_collision-2** (session_collision-1 reached through
/// `TelepathyHandle::stop_session`): deleting a contact that was dialed through
/// `start_session` replaces the desired runtime, which cancels the manager
/// iteration. Any *other* incoming accept that is parked at its `get_contact`
/// lookup at that moment resumes after the drain and is published as a live
/// session on the closing endpoint, so the removal's runtime revision is never
/// applied and the manager never comes back.
///
/// Interleaving forced by the test (A = the user, B = the deleted contact,
/// D = a second dialed contact, C = the incoming caller):
/// 1. A dials B and D; both sessions are live. A knows C as a contact but never
///    dialed it.
/// 2. A's `ContactLookupProbe` parks the first `get_contact` for C; C's dial
///    completes the QUIC handshake and the accept task is frozen inside the live
///    iteration.
/// 3. A calls `stop_session(&contact_b)`. The desired runtime loses B, the old
///    iteration is cancelled and its teardown drains the map — tearing down A's
///    session with D, whose `session_cleaned_up` line marks that the drain is done
///    (B's own session is torn down by `stop_session` itself and cannot serve as
///    the marker).
/// 4. The park is released; the accept task publishes a session for C on the old
///    endpoint.
///
/// Fails on current code: the assertion `stop_session's runtime revision must be
/// applied once the parked accept resumes` fails — the manager teardown is stuck
/// joining the accept task, which now owns a live session.
///
/// Fix direction: as for session_collision-1 — re-validate the iteration after the
/// contact lookup in `accept_incoming_session` / before publishing in
/// `initialize_session`, and close the connection instead of installing a session.
#[tokio::test(flavor = "multi_thread")]
async fn race_session_collision_stop_session_lets_parked_incoming_session_survive() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec_config = CodecConfig::new(true, true, 5.0);

    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let key_c = SecretKey::generate();
    let key_d = SecretKey::generate();
    let contact_a = contact("collision-stop-a", &key_a);
    let contact_b = contact("collision-stop-b", &key_b);
    let contact_c = contact("collision-stop-c", &key_c);
    let contact_d = contact("collision-stop-d", &key_d);
    let peer_c = contact_c.get_peer_id();
    let peer_d = contact_d.get_peer_id();

    let client_a = build_client_with_options(
        relay_map,
        key_a,
        vec![contact_b.clone(), contact_c.clone(), contact_d.clone()],
        &codec_config,
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
        None,
        ManagerLifecycle::Restartable,
    )
    .await;
    let client_b = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let client_c = build_client(
        relay_map,
        key_c,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    let client_d = build_client(
        relay_map,
        key_d,
        vec![contact_a.clone()],
        &codec_config,
        mock_host(),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;

    // 1. A dials B and D; both sessions are live and fully running.
    client_a.telepathy.start_session(&contact_b).await;
    client_a.telepathy.start_session(&contact_d).await;
    wait_for_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    wait_for_sessions(&client_a, &contact_d, &client_d, &contact_a).await;
    wait_for_active_transport(&client_a, "client_a before stop_session").await;
    assert!(
        client_a
            .telepathy
            .inner
            .session_states
            .read()
            .await
            .get(&peer_c)
            .is_none(),
        "precondition: client_a must not hold a session for client_c"
    );
    let d_session_on_a = client_a
        .telepathy
        .inner
        .session_states
        .read()
        .await
        .get(&peer_d)
        .map(|state| state.id())
        .expect("client_a should hold the session for client_d");

    // 2. C dials A; A's accept task parks inside the contact lookup.
    client_a.contact_lookup_probe.park_next(peer_c.as_bytes());
    client_c.telepathy.start_session(&contact_a).await;
    client_a.contact_lookup_probe.wait_parked().await;

    // 3. The user deletes B while the accept is parked. Removing B from the
    //    desired runtime cancels the iteration; the new iteration publishes
    //    (`manager_active`) once the removal's revision is applied.
    let stop_and_apply = async {
        let runtime_applied = client_a
            .telepathy
            .inner
            .core_state
            .manager_active
            .notified();
        tokio::pin!(runtime_applied);
        runtime_applied.as_mut().enable();
        client_a.telepathy.stop_session(&contact_b).await;
        runtime_applied.await;
    };
    let stop = tokio::time::timeout(RESTART_BUDGET, stop_and_apply);
    tokio::pin!(stop);
    let d_session_log = d_session_on_a.to_string();
    let drained_markers = ["session_cleaned_up", d_session_log.as_str()];
    tokio::select! {
        biased;
        _ = wait_for_log_line(
            &drained_markers,
            "client_a's iteration teardown must drain the map and tear down its session with client_d",
        ) => {}
        _ = &mut stop => {}
    }

    // 4. Let the parked accept resume; it must observe the cancelled iteration.
    client_a.contact_lookup_probe.release_parked();
    let stop_completed = matches!(stop.await, Ok(()));
    let ghost_session_on_a = client_a
        .telepathy
        .inner
        .session_states
        .read()
        .await
        .get(&peer_c)
        .map(|state| state.id());

    let _ = tokio::time::timeout(CLEANUP_BUDGET, client_c.telepathy.shutdown()).await;
    let cleanup_a = tokio::time::timeout(CLEANUP_BUDGET, client_a.telepathy.shutdown()).await;
    let _ = tokio::time::timeout(CLEANUP_BUDGET, client_b.telepathy.shutdown()).await;
    let _ = tokio::time::timeout(CLEANUP_BUDGET, client_d.telepathy.shutdown()).await;

    assert!(
        stop_completed,
        "stop_session's runtime revision must be applied once the parked accept resumes; the \
         accept task may not publish a session on a cancelled manager iteration (ghost session \
         for client_c still in client_a's map: {ghost_session_on_a:?})"
    );
    assert!(
        ghost_session_on_a.is_none(),
        "no session may be published after the cancelled iteration; found {ghost_session_on_a:?}"
    );
    assert!(
        cleanup_a.is_ok(),
        "client_a shutdown must complete after the stop_session"
    );
}
