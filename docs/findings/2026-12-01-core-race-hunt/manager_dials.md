---
title: Core race hunt — manager_dials (manager teardown vs. in-flight dials and accepts)
date: 2026-12-01
module: telepathy-core
tags: [race-condition, session-manager, teardown, direct-dial, incoming-accept, notify_waiters, cancellation]
problem_type: race-condition
---

# manager_dials race hunt

Scope: `start_manager`, `session_manager` (teardown), `open_session`,
`open_room_session`, `reconcile_room_dials`, `RoomDialScheduler`,
`InFlightDials`, `SessionAvailability`. Tests live in
`rust/telepathy-core/tests/core_integration_test/runtime/manager_teardown.rs`.

## Summary

**Status (2026-12-01):** manager_dials-1 and manager_dials-2 are **Fixed**. Each
manager iteration now owns a child `CancellationToken` (`iteration_scope`) that is
cancelled as the first teardown step; direct dials select on it instead of the
`notify_waiters()` signal, and `initialize_session` re-checks it (and
`stop_manager`) under the `session_states` write lock before publishing. The
unnumbered `handle.await?` suspect is also **Fixed** (see the end of this doc).
Write-up: [manager-iteration-scope-for-dials-and-accepts-2026-12-01.md](../../solutions/runtime-errors/manager-iteration-scope-for-dials-and-accepts-2026-12-01.md).

| ID | status | location | mechanism | test | observed failure |
|---|---|---|---|---|---|
| manager_dials-1 | **Fixed** — dials select on the per-iteration token; `initialize_session` re-checks it under the map write lock | `core.rs:783-849` (`open_session`), `core.rs:578` (teardown `notify_waiters`) | Direct dial parked in `session_status(Connecting)` misses `cancel_outbound_connections.notify_waiters()`; no re-validation before `initialize_session` | `race_manager_dials_parked_connecting_dial_survives_manager_teardown` | see below |
| manager_dials-2 | **Fixed** — accepts carry the per-iteration token and `initialize_session` re-checks it under the map write lock | `core.rs:677-712` (`accept_incoming_session`), `core.rs:587-588` (`handle.await?`) | Incoming accept parked in `get_contact` after the handshake never re-checks `stop_manager`/`iteration_cancellation` before `initialize_session` | `race_manager_dials_parked_incoming_accept_survives_manager_teardown` | see below |

## Evidence

Both tests failed on **10 of 10 attempts** (`--retries 9`), each attempt in ~2 s,
from `rust/` on `master` @ 82e8612:

```sh
CARGO_TARGET_DIR=<target> cargo nextest run -p telepathy_core --test core_integration_test \
  --features integration-testing -E 'test(race_manager_dials)' --no-fail-fast --retries 9
```

```
TRY 10 FAIL [   1.823s] race_manager_dials::race_manager_dials_parked_connecting_dial_survives_manager_teardown
TRY 10 FAIL [   1.921s] race_manager_dials::race_manager_dials_parked_incoming_accept_survives_manager_teardown
Summary [  20.247s] 2 tests run: 0 passed, 2 failed
```

How the ordering is forced (the tests make no scheduling assumptions): the gated
client first holds a live session with a helper peer; the manager teardown is
parked in `manager_state(Stopped)` and released; the parked dial/accept is
released only once the helper session has disappeared from the gated client's
`session_states`, which `reset_sessions()` drains synchronously right after
`cancel_outbound_connections.notify_waiters()`. That disappearance is therefore a
positive, bounded signal that the notify has already fired. Every wait is
bounded (15 s) and the whole test finishes in ~2 s, well inside nextest's slow
timeout. (An earlier cut of these tests used a current-thread runtime; that
deadlocks in the harness's `shared_relay_map()`, which blocks the calling thread
on `RELAY_DETAILS.wait()` while the relay task it just spawned needs that same
runtime.)

## manager_dials-1: direct dial parked in its Connecting callback survives manager teardown

### Where

* `rust/telepathy-core/src/internal/core.rs:783-849` — `open_session`: `begin_outbound_attempt` → `emit_outbound_status(Connecting).await` → `select! { cancel_outbound_connections.notified() | connect_future }` → on `Some(connection)` straight into `initialize_session(peer, connection, Some(generation), None, Some(in_flight))`. There is no `is_current_direct_attempt` / `stop_manager` / `iteration_cancellation` check after the connect resolves, and the `select!` is not `biased` toward the cancel branch.
* `rust/telepathy-core/src/internal/core.rs:574-591` — manager teardown: `manager_state(Stopped).await` → `cancel_outbound_connections.notify_waiters()` → `outbound_attempts.clear()` → `reset_sessions()` (drains `session_states`) → `for handle in handles { handle.await?; }` → `endpoint.close()`.

Compare `open_room_session` (`core.rs:733-747`), which after `connect` re-checks `launch.cancel.is_cancelled() || !self.is_current_room_dial(...)` and closes the connection. Direct dials have no equivalent guard and no per-iteration token; their only cancellation signal is `notify_waiters()`, which stores no permit.

### Interleaving

1. `start_session(B)` → manager loop spawns the dial task `T`. `T` emits `Connecting` through the `session_status` callback. In production this is an FRB call into Dart and can take arbitrarily long; the test parks it.
2. `restart_manager()` cancels the iteration token. The manager loop takes `iteration_cancellation.cancelled()`, breaks with `Continue`, and runs teardown. It reaches `cancel_outbound_connections.notify_waiters()` while `T` has not yet polled `notified()` once, so there is no registered waiter and nothing is woken (no permit is stored, unlike `notify_one`).
3. Teardown continues: `outbound_attempts.clear()`, `reset_sessions()` drains `session_states`, then `handle.await?` on `T` — which is still parked in the callback. The manager task suspends here.
4. The callback returns. `T` polls `notified()` (pending, forever) and `connect_future`. The QUIC connection to B succeeds. `T` calls `initialize_session`, which takes `session_states.write()`, finds the map empty (it was just drained), installs a new `SessionState` for B, publishes it, spawns the connection monitor (which later emits `Connected`), and enters `session_outer`.
5. The old iteration's teardown is still blocked on `handle.await?` for `T`; `T` only exits when its connection closes, and `endpoint.close()` — which would close it — is *after* the join. Deadlock.

### Evidence

```
thread 'race_manager_dials::race_manager_dials_parked_connecting_dial_survives_manager_teardown' panicked at
telepathy-core/tests/core_integration_test/race_manager_dials.rs:502:20:
manager_dials-1: stale task installed a session for d14eb5f17da1d57f50d592cb87ae5fc13472304bfcd9de384114b80668e7145f
after the manager teardown drained the session map; restart_manager() never completes because the
torn-down iteration joins that task, now parked in session_outer
```

10/10 attempts.

### Why it is a bug

* `restart_manager()` (and `TelepathyHandle::shutdown()`, which joins the manager handle) never returns. In the Flutter app every reconnect/settings change that races a slow `session_status` callback hangs the "restarting" state indefinitely.
* A zombie session tied to the *old* endpoint is published to the UI (`Connected`) while the manager reports `Stopped`; nothing will ever tear it down through the normal path, and the next iteration would dial the same peer again (second session/collision on a dead iteration).
* The same window exists for the unbiased `select!`: if `notify_waiters()` and a completed `connect()` land in the same poll, the branch is chosen at random.

### Fix direction

* Give direct dials the same per-iteration/per-launch `CancellationToken` that room dials carry (`launch.cancel`), cancelled from teardown *before* `notify_waiters()`, and select on it `biased;` first.
* Independently, after `connect` resolves in `open_session`, re-validate `is_current_direct_attempt(peer, generation)` and `!stop_manager.is_cancelled() && !iteration_cancellation.is_cancelled()` and close the connection if stale — mirroring `open_room_session`.
* `cancel_outbound_connections` could become a `CancellationToken` (or use `notify_one` semantics with a stored permit) so a dial that registers late still observes the teardown.

## manager_dials-2: incoming accept parked in `get_contact` survives manager teardown

### Where

* `rust/telepathy-core/src/internal/core.rs:677-712` — `accept_incoming_session`: `select! { biased; stop_manager.cancelled() | iteration_cancellation.cancelled() | accepting }` guards only the handshake. After it resolves: `self.callbacks.get_contact(peer_id).await` (platform-channel call in production) → `is_admitted_room_peer` → `handoff_incoming_candidate` → `initialize_session(...)` with no re-check of either token.
* The accept task is pushed onto `handles` (`core.rs:493-506`) and therefore joined by teardown at `core.rs:587-588`.

### Interleaving

1. A dials B. B's manager loop spawns `accept_incoming_session`; the QUIC handshake completes; the task calls `get_contact(A)` and is parked there (the test's one-shot `ContactLookupPark`).
2. `restart_manager()` on B. Teardown reaches `manager_state(Stopped)`, then `notify_waiters()`, `outbound_attempts.clear()`, `reset_sessions()` (map drained), and suspends on `handle.await?` for the parked accept task.
3. The accept task is released. `handoff_incoming_candidate(A)` returns `None` (no attempt), `initialize_session` installs a session for A on the torn-down iteration and runs `session_outer`.
4. Teardown never finishes; the restart never applies.

### Evidence

```
thread 'race_manager_dials::race_manager_dials_parked_incoming_accept_survives_manager_teardown' panicked at
telepathy-core/tests/core_integration_test/race_manager_dials.rs:502:20:
manager_dials-2: stale task installed a session for b933b5504eb86db38230e09fbc667314b372eb6d82cbf620199de558bc08dcde
after the manager teardown drained the session map; restart_manager() never completes because the
torn-down iteration joins that task, now parked in session_outer
```

10/10 attempts. The same mechanism is reproduced through `restart_manager` with
a live third peer and through `stop_session` in
[session_collision.md](session_collision.md) (both 5/5).

### Why it is a bug

Same user-visible consequence as manager_dials-1 on the answering side: any incoming connection whose `get_contact` lookup is slow at the moment the manager restarts or shuts down pins the old iteration forever. `shutdown()` hangs as well, because `TelepathyHandle::shutdown` joins the manager handle.

### Fix direction

After `get_contact` resolves, re-check `stop_manager.is_cancelled()` / `iteration_cancellation.is_cancelled()` and close the connection; or run the lookup inside the same `select!` as the tokens.

## Refuted hypotheses

Checked by reading the code; none of these held up, so no test was written.

1. **`InFlightDials::wait_landed` lost wakeup** (`core.rs:4556-4566`): the future is pinned and `enable()`d before the predicate is checked, and `InFlightDial::drop` notifies after updating the map, so a landing between check and await is observed. It is also bounded by `WINNING_DIAL_WAIT` (5s) in `wait_for_winning_dial`.
2. **`SessionAvailability::wait_for_change` across generation bumps** (`core.rs:4318-4335`): same pinned+`enable()` discipline; `terminalize_all` / `complete_direct_attempt` bump the generation under the std mutex and notify after unlocking.
3. **`RoomDialScheduler::cancel_all` between `take_ready` and spawn**: `room_dials` is owned by the manager task; `cancel_all` is only called from `reconcile_room_dials`/teardown on that same task, so it cannot interleave with the launch loop. `complete` ignores events whose `(room_generation, attempt_id)` do not match the current dial, and `next_attempt_id` is monotonic per scheduler, so stale events cannot corrupt rearm/backoff state.
4. **`request_room_reconcile` wakeup lost** (`core.rs:161`): it uses `notify_one`, which stores a permit when no waiter is registered, so a request that fires while the manager is inside another arm is consumed on the next loop.
5. **`reconcile_room_dials` acting on a departed room**: `desired` is a consistent `(generation, peers)` snapshot taken under the read lock; a `join_room` that replaces the generation during the subsequent awaits causes the next reconcile to `cancel()` every old-generation dial (`retain` → `dial.cancel.cancel()`), and `open_room_session` re-checks `launch.cancel` / `is_current_room_dial` after `connect` before initialising.
6. **`start_manager` retry loop dropping buffered requests**: on `Continue` the same `receive_session` is reused, so buffered `(PublicKey, u64)` requests are processed by the next iteration; `try_start_session` gates on `await_runtime_applied` (bounded by `START_SESSION_RUNTIME_TIMEOUT`) before sending, and a full channel merely back-pressures `send().await`. `shutdown()` during the backoff selects `stop_manager.cancelled()` first (`biased;`) and breaks.
7. **Superseded direct attempt emitting stale status**: a second `try_start_session` while a dial is in flight gets the *same* attempt id from `begin_direct_attempt`, is coalesced by `direct_dials.insert`, and `emit_outbound_status` filters any status whose generation is not the current `outbound_attempts` entry.

### Suspected but not reproduced

* **Fixed (no test).** `session_manager` teardown propagated a `JoinError` from `handle.await?` and skipped both the remaining joins and `endpoint.close()` (`core.rs:587-588`). The mechanism is real: a panicked session/dial/accept task returned early, the remaining handles were detached, and the retry loop started a new iteration while the old endpoint (kept alive by the detached tasks' clones) and its session tasks were still running. The teardown now logs each join failure, joins every handle, closes the endpoint, and then returns the first join error, so the manager still reports `Failed` and retries as before. A deterministic test would need a task to panic on demand, which only a test-only production hook could provide, so none was added.
* **Fixed with manager_dials-1.** `open_session` and `open_room_session` used an unbiased `select!` between cancellation and `connect`. Direct dials now select `biased;` on the iteration token, and every dial (room dials included) is re-checked under the map write lock in `initialize_session`, so the arm order no longer decides whether a session is published.
