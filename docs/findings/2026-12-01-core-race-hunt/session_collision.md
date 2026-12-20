---
title: Core race hunt — session_collision (session init, collision resolution, candidate registry, teardown)
date: 2026-12-01
module: telepathy-core
tags: [session-collision, race-condition, manager-restart, incoming-accept, ghost-session, integration-tests]
problem_type: race-condition
---

# session_collision — race hunt findings

Scope: `accept_incoming_session`, `initialize_session`, `session_outer` teardown,
`PendingSessionCandidateRegistry` and leases, `handoff_incoming_candidate`,
`publish_session_locked`, `SessionIo`/`SessionTransport`, and the
`TelepathyHandle::start_session` / `try_start_session` / `stop_session` paths in
`rust/telepathy-core/src/internal/{core,helpers,state}.rs` and `internal.rs`.

Reproductions live in
`rust/telepathy-core/tests/core_integration_test/session/collision_races.rs`:

```sh
cd rust
CARGO_TARGET_DIR=<target> cargo nextest run -p telepathy_core --test core_integration_test \
  --features integration-testing -E 'test(race_session_collision)'
```

## Summary

**Status (2026-12-01):** session_collision-1 and session_collision-2 are **Fixed**
by the same change as manager_dials-1/-2: `initialize_session` re-checks the
manager iteration's cancellation token (and `stop_manager`) under the
`session_states` write lock and closes the connection instead of publishing.
Write-up: [manager-iteration-scope-for-dials-and-accepts-2026-12-01.md](../../solutions/runtime-errors/manager-iteration-scope-for-dials-and-accepts-2026-12-01.md).

| ID | Status | Location | Mechanism | Test | Observed failure |
|---|---|---|---|---|---|
| session_collision-1 | **Fixed** — `initialize_session` refuses to publish on a cancelled manager iteration (checked under the map write lock) | `core.rs` `accept_incoming_session` (~677–721) / `initialize_session` (~855–900) | Incoming accept races the manager iteration only during the QUIC handshake; after the `get_contact` await it publishes a session with no re-validation, so an accept that resumes after `reset_sessions` drained the map installs a ghost session the teardown then waits on forever | `race_session_collision_incoming_accept_publishes_ghost_session_after_iteration_cancel` | `restart_manager must complete once the parked accept resumes …` (5/5 tries) |
| session_collision-2 | **Fixed** — same change; `stop_session` cancels the iteration token, so the parked accept closes its connection | same, reached through `TelepathyHandle::stop_session` (`internal.rs` ~795) | `stop_session(P)` cancels the manager iteration (desired-runtime replacement); a parked incoming accept from P resumes after the drain and installs a live session for the contact the user just deleted; the removal's runtime revision is never applied | `race_session_collision_stop_session_lets_parked_incoming_session_survive` | `stop_session's runtime revision must be applied once the parked accept resumes …` (5/5 tries) |

## Evidence

Unified run of every race-hunt test on `master` @ 82e8612 (`cargo nextest run -p
telepathy_core --test core_integration_test --features integration-testing -E
'test(race_)' --no-fail-fast`; the repo profile retries each test four times):

```
TRY 5 FAIL [  10.009s] race_session_collision::race_session_collision_incoming_accept_publishes_ghost_session_after_iteration_cancel
  panicked at telepathy-core/tests/core_integration_test/race_session_collision.rs:185:5:
  restart_manager must complete once the parked accept resumes; the accept task may not publish a
  session on a cancelled manager iteration (ghost session for client_c still in client_a's map: Some(04cd3e42-2649-403c-b45f-d027ffd3aafa))

TRY 5 FAIL [  10.187s] race_session_collision::race_session_collision_stop_session_lets_parked_incoming_session_survive
  panicked at telepathy-core/tests/core_integration_test/race_session_collision.rs:364:5:
  stop_session's runtime revision must be applied once the parked accept resumes; the accept task
  may not publish a session on a cancelled manager iteration (ghost session for client_c still in
  client_a's map: Some(df9d4062-2530-4a78-8a45-1508e9f10c77))
```

Both tests failed on all five attempts. The same mechanism is reproduced from the
manager-teardown side by `race_manager_dials_parked_incoming_accept_survives_manager_teardown`
([manager_dials.md](manager_dials.md)); fix the cause once and all three flip.

## Investigated and refuted (no reproduction left behind)

These were examined against the hunting checklist and found to be guarded on the
current code; they are recorded so the next reader does not repeat the work.

* **Stale teardown removing a newer replacement's map entry.** The tail of
  `initialize_session` computes `still_current` under the `session_states` write
  lock and only removes/emits under that guard; the deferred-room-predecessor
  restore also re-checks `current.id == state.id` under the same lock. No
  interleaving found where a stale `session_outer` removes or cancels a newer
  entry.
* **Collision read→write upgrade.** `initialize_session` reads the existing
  session under the *write* lock (single acquisition), so no upgrade window.
* **Three-way collision (existing E + two incoming I1/I2).** `try_install`
  cancels the superseded candidate and carries `terminal_pending` only for the
  same predecessor; both the candidate's promote step and the lease `Drop`
  compare the registry entry id under the registry mutex. The loser closes its
  connection and returns; no stale publication path found.
* **`release_pending` TOCTOU.** The session-map read guard is held through the
  synchronous slot release; no await between the relation check and the release.
* **`PendingSessionCandidateLease::cancelled()` during awaits.** Every `select!`
  in the deferred-candidate path races `candidate.cancelled()` and
  `connection.closed()`, and the promotion re-validates `is_cancelled()` plus
  `current.id == old_state.id` under the write lock.

## Suspected, not reproduced (out of time / adjacent scope)

* **Same ghost-session mechanism via our own outbound dial** (**Fixed**: this is
  manager_dials-1)
  (`open_session` → `connect_future` → `initialize_session`): the dial task is
  spawned by the manager loop and joined in the same `for handle in handles`
  loop; `cancel_outbound_connections.notify_waiters()` is a lost-wakeup-prone
  `Notify` (no `enable()`), and a dial that connects after `reset_sessions`
  would publish a session on the closing endpoint with the same wedged teardown.
  Belongs to the manager_dials scope; not tested here.
* **Idle predecessor blocks a fresh same-identity candidate.** A deferred
  candidate only promotes once the predecessor finishes; an idle predecessor
  whose remote crashed (no goodbye) stays current until the QUIC idle timeout,
  during which the restarted peer's `Hello` is buffered unanswered. This is a
  liveness limitation of the design rather than a race, so no test was written.
