---
title: Network race audit — runtime findings
date: 2026-12-18
module: telepathy-core
tags: [race-hunt, runtime, manager, readiness, restart, join-room, room-dials]
problem_type: race-condition
---

# Network race audit: runtime

Scope: `rust/telepathy-core/src/internal/runtime/` (`intent.rs`, `manager/mod.rs`,
`manager/iteration.rs`, `manager_states.rs`, `endpoint.rs`, `room_dials.rs`,
`retry.rs`) and the facade `rust/telepathy-core/src/internal.rs`, audited on
`master` @ `cbbe3e6e` (after the actor refactor, PRs #134–#136). Reproductions live
in `rust/telepathy-core/tests/core_integration_test/race_audit_runtime.rs`. The
repo nextest profile uses `retries = 4`, so a test must fail five consecutive
attempts to be reported FAILED.

## Summary

| ID | Status | Where | Mechanism | Test | Attempts failed |
|---|---|---|---|---|---|
| runtime-1 | **Confirmed** | `runtime/manager/mod.rs` `ManagerHandle::restart` | `restart_manager()` bumps the revision and waits for readiness without checking that a manager was ever started; nothing can apply the revision, so the call never returns | `race_audit_runtime_restart_manager_never_returns_without_a_started_manager` | 5/5 × 3 runs, 5/5 under CPU load |
| runtime-2 | **Confirmed** | `internal.rs` `TelepathyHandle::join_room_with_operation` | a join whose operation is cancelled while it waits for readiness still enters `begin_join`, which reports `CallAlreadyActive` when the slot was claimed meanwhile instead of the no-op `Ok(())` the facade promises | `race_audit_runtime_cancelled_join_reports_call_already_active_after_readiness_wait` | 5/5 × 3 runs, 5/5 under CPU load |
| runtime-3 | **Confirmed** (pre-existing) | `runtime/room_dials.rs` `RoomDialScheduler::complete` | every room-dial worker exit counts as a failed retry, including a dial that published a session and ran until that session ended; a peer whose leg drops ten times in one room generation is never redialled again | `internal::runtime::room_dials::tests::keeps_redialing_a_member_whose_every_dial_published_a_session` (unit, synthetic clock) | 5/5 |

Two more public surfaces of runtime-1, the prepared identity switch commit and
the CLI's `restart_manager`, are recorded in [facade.md](facade.md).

## runtime-1: `restart_manager()` never returns when no manager has been started

**Status: Confirmed.**

### Where

`rust/telepathy-core/src/internal/runtime/manager/mod.rs`, `ManagerHandle::restart`:

```rust
if call_slot.current() != CallSlotState::Idle {
    return Err(ErrorKind::ManagerRestartDuringCall.into());
}
let revision = runtime.restart_desired_runtime_infallible();
runtime.wait_for_runtime_applied(revision).await.map(drop)
```

`started` is consulted by `start_session` and `await_runtime_applied` but not here.
`wait_for_runtime_applied` only ever resolves on `mark_runtime_applied`,
`mark_runtime_setup_failed`, a revision change or `stop_manager`; none of those
happen without a manager task.

### Trigger

1. `TelepathyHandle::new`, then `set_identity(key)` (installs identity and revision 1).
2. `restart_manager()` is called before `start_manager()` / `start_manager_and_wait()`.
   The slot is idle, so the revision advances to 2 and the call parks on
   `Readiness::Pending` forever. Only `shutdown()` (cancelling `stop_manager`)
   would release it with `RuntimeManagerStopped`.

### Symptom

The caller awaits forever with no timeout. The plan's boundary rule is that "a
missing manager, readiness timeout or closed dial queue yields `RuntimeNotReady`";
`try_start_session`, `start_call` and `join_room` honour it on the same handle,
`restart_manager` does not. The Flutter bindings expose `restartManager()` and the
contacts list calls it fire-and-forget on a failed manager; the CLI awaits it.

### Reproduction

`race_audit_runtime_restart_manager_never_returns_without_a_started_manager`:
installs an identity without starting the manager, calls `restart_manager()`,
confirms the future is pending, then polls it for 2 s.

```
runtime-1: restart_manager() never returned on a handle whose manager was never started
(still pending after 2s); expected Err(RuntimeNotReady) because no manager exists to apply
the requested revision
```

### Fix direction

Return `ErrorKind::RuntimeNotReady` from `ManagerHandle::restart` when
`!self.started` (the post-shutdown case is already covered by
`wait_for_runtime_applied`'s `stop_manager` check). Optionally bound the readiness
wait with the existing 30 s `START_SESSION_RUNTIME_TIMEOUT` as well.

**Validated against a candidate fix:** adding `if !self.started { return
Err(RuntimeNotReady) }` before the revision bump turns the test green.

### Resolution

`RuntimeIntent` owns the manager start latch and a single 30-second readiness
wait. Restart refuses an unstarted manager before advancing the revision.
`race_audit_runtime_restart_manager_never_returns_without_a_started_manager`
guards the refusal. `race_audit_runtime_start_manager_and_wait_times_out_during_setup`
holds `ManagerStartingGate` through the real 30-second deadline (C18).

## runtime-2: a cancelled room join reports `CallAlreadyActive` after its readiness wait

**Status: Confirmed.**

### Where

`rust/telepathy-core/src/internal.rs`, `TelepathyHandle::join_room_with_operation`:

```rust
self.manager.await_runtime_applied(&self.runtime, operation).await?;
self.room_joins.join(member_strings, operation).await
```

`await_runtime_applied` returns `Ok(None)` when `operation` is cancelled first.
Unlike `start_call_with_operation` (which returns `Ok(())` on `None`), the join
ignores the `None` and enters `RoomJoins::join`, whose first step is
`RoomRegistry::begin_join` → `try_acquire_with_snapshot(RoomCall)`. Only after
that does `join` notice the cancelled operation and unwind.

### Trigger

1. The manager is still in `Starting` (frontend busy, endpoint binding); a
   `join_room_with_operation(.., op)` parks in `await_runtime_applied`.
2. Another owner claims the call slot: here `prepare_identity_switch` (an
   `IdentitySwitch` lease); in the app, any call that reaches `reserve_call` on
   the same readiness wakeup.
3. `op` is cancelled (user navigated away / the Dart side abandoned the join).
   The join proceeds into `begin_join`, finds the slot busy, and returns
   `Err(CallAlreadyActive)`.

### Symptom

A join the user already cancelled surfaces a "A call is already active" error to
the caller, contradicting the facade's documented rule ("a start that observes
cancellation before handoff is a successful no-op"). In the common idle-slot
case the bug is masked: the slot is acquired and released again inside `join`.

### Reproduction

`race_audit_runtime_cancelled_join_reports_call_already_active_after_readiness_wait`:
stalls the manager on `Starting` with `ManagerStartingGate`, parks the join on
readiness (asserted pending), claims the slot with a prepared switch, cancels the
operation and awaits the join.

```
runtime-2: join_room_with_operation reported A call is already active after its operation was
cancelled during the readiness wait; expected Ok(()) because a start that observes cancellation
before handoff is a no-op
```

### Fix direction

Treat the `None` from `await_runtime_applied` as `return Ok(())` in
`join_room_with_operation`, mirroring `start_call_with_operation`.

**Validated against a candidate fix:** matching `let Some(_directory) =
...await_runtime_applied(..).await? else { return Ok(()) }` turns the test green.

### Resolution

The shared readiness wait returns `Cancelled` when the operation is cancelled.
Room join returns `Ok(())` before entering the room registry in this case.
`race_audit_runtime_cancelled_join_reports_call_already_active_after_readiness_wait`
guards the path with an occupied call slot.

## runtime-3: room-dial retry exhaustion counts sessions that succeeded

**Status: Confirmed.** Found by reading in this scope and confirmed by the
orchestrator with a unit test on an injected clock.

### Where

`rust/telepathy-core/src/internal/runtime/room_dials.rs`
`RoomDialScheduler::complete`, fed by `Iteration::serve`'s
`WorkerExit::Room(event) => self.room_dials.complete(event, Instant::now())`.

### Mechanism

`open_room_session` runs `initialize_session` and then the session loop until the
session ends, so the worker only reports `WorkerExit::Room` when the *session*
exits, however long after a successful dial. `complete` unconditionally does
`retries += 1; next_attempt_at = now + backoff(retries)`, and `take_ready` skips a
dial once `retries >= ROOM_DIAL_MAX_RETRIES` (10). Nothing resets `retries` when a
dial succeeds. Ten drops of the same leg within one room generation (≈81 s of
cumulative backoff, e.g. a Wi‑Fi flap on both sides) therefore stop *this side*
from ever redialling that member; recovery depends on the peer dialling us or on
a manual `start_session`, which bypasses the scheduler.

This predates the refactor (`core.rs` at `3617532` behaved the same) and is
recorded so a later hunt does not rediscover it.

### Reproduction

An integration test cannot force this in a useful budget: `next_attempt_at` is
compared against the `Instant::now()` the manager loop supplies, and tokio time
cannot be paused on the multi-thread runtime the relay map needs. The scheduler
takes every timestamp as an argument, though, so the reproduction is a unit test
in `room_dials.rs` that drives the production scheduler directly.

`keeps_redialing_a_member_whose_every_dial_published_a_session` joins a room,
then ten times: takes the ready dial, marks the member admitted and connected,
advances the clock by an hour, drops the session, and completes the dial. Each
loop is one dial that succeeded and a session that lasted an hour, so on a real
clock this is ten hours of a room call with one flaky member.

```
BUG runtime-3: after 10 dials that each published an hour-long session the scheduler no
longer dials the member; the retry bound counts dials that succeeded, so a long room
call silently loses a member whose leg keeps dropping
```

Failed 5 of 5 attempts (about 30 ms each).

**Correction (2026-12-18 review).** The member is lost after **nine** drops, not ten:
when the session ends, `reconcile` charges a retry through the existing-session path
(`room_dials.rs:82`) before the worker's `complete` charges another (`:162`). The test
therefore fails earlier than its assertion, on the `take_ready(..).pop().unwrap()` at
`room_dials.rs:434`, not with the message above. It still fails before a fix and passes
after one; the [fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md) (phase 6) corrects the loop.

### Fix direction

Reset `retries` (and `next_attempt_at`) when a dial publishes a session that is
admitted (`has_live_session` becoming true), or have the worker report a distinct
`RoomDialEvent::SessionEnded` that `complete` treats as a fresh start.

**Validated against a candidate fix:** `dial.retries = 0` when `has_live_session`
becomes true in `reconcile`. The new test and the existing
`stops_redialing_a_peer_after_the_retry_bound` both pass, so dials that never
publish a session still exhaust. Reverted.

## Investigated and ruled out

- **`wait_for_runtime_applied` lost wakeups across `advance`/`mark_runtime_applied`:**
  every notifier runs under the `desired_runtime` mutex after `enable()`;
  superseded/stopped/failed are re-checked under the lock each loop.
- **`record_start` TOCTOU on revision or queue across the identity gate:** the
  revision and `original_queue` captured before the gate are re-validated under
  the mutex afterwards; a same-revision retry with a new queue is rejected as
  `RuntimeNotReady` (unit-tested in `intent.rs`).
- **`submit_start` turn arriving after the caller's `select!` observed
  supersession/stop/closure:** the closure is guarded by `submit_if_current`
  inside the turn, so a late turn neither records an attempt nor consumes the
  permit; `OwnedPermit` is released with the dropped closure.
- **`Iteration::dial` coalescing a second start into an in-flight dial that then
  fails:** the second request shares the live attempt id and completes with the
  first dial's outcome; that is the documented coalescing rule, not a stale
  token.
- **`ManagerStates` ordering / `Stopped` pinning teardown:** re-verified on the
  new dispatcher — `Flush` is queued behind every prior `Deliver`, each
  `Deliver` is polled once in emission order, and `Stopped`/`Failed` never gate
  `drain()`.
- **`drain()` ordering (`Stopped` before cleanup, joins after error, endpoint
  close):** holds on the current code, including a panicked directory turn
  (`DirectoryState::drop` signals the sessions the turn left behind).
- **`setup_endpoint` cancel arms:** all three `select!`s are `biased` toward
  `stop_manager` and the iteration token before `bind()`/`online()`; the
  abandoned `Starting` receiver drops the callback.
- **`Manager::run` backoff not interruptible:** `runtime.cancellation.cancelled()`
  is selected alongside `stop_manager`, so a restart or identity change skips
  the remaining delay.
- **`restart_manager` × 2:** the earlier caller receives `RuntimeSuperseded`, the
  later one waits for its own revision; consistent with the plan.
- **`restart_manager` after `shutdown`:** `wait_for_runtime_applied` checks
  `stop_manager` first and returns `RuntimeManagerStopped`.
- **`RoomJoins` registration vs `cancel_unpublished`:** `register_controller`
  re-checks `operation.is_cancelled()` under the controllers mutex; a late join
  never spawns behind the shutdown drain (unit-tested in `room/join.rs`).
- **`RoomDialScheduler::complete` with a stale `(generation, attempt_id)`:** the
  entry has already been replaced or removed, so the event is ignored without
  touching the successor's `in_flight`.
- **Reconcile tick racing a rejoin:** an old-generation launch is closed by
  `open_room_session`'s `is_current_dial` check after connect and cancelled by
  the next `retain`; at most one wasted dial.
- **`audio_test` early `?` on `reset_peer_output_volume`:** only reachable via a
  poisoned mutex, so not reproducible through the API.
