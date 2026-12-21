---
title: Core race hunt — state_lifecycle findings
date: 2026-12-01
module: telepathy-core
tags: [race-hunt, state-lifecycle, manager-teardown, shutdown, call-slot, callbacks]
problem_type: race-condition
---

# Core race hunt: state_lifecycle

Scope: `rust/telepathy-core/src/internal/state.rs` (CallSlot, CoreState runtime
revision, PreparedSwitchLease/PreparedIdentitySwitch, SessionState + Drop), the
`session_inner`/`call_handshake`/`SessionIo` parts of `core.rs`, and the public
wrappers in `helpers.rs` / `internal.rs` (`start_manager`, `restart_manager`,
`shutdown`, `set_identity`, `stop_session`, `end_call`, `start_call`).

Reproductions live in
`rust/telepathy-core/tests/core_integration_test/runtime/manager_states.rs`. All of
them FAIL on the current code; the nextest profile here uses `retries = 4`, so a
test has to fail five consecutive tries to be reported FAILED.

## Summary

| ID | status | location | mechanism | test | observed failure |
|---|---|---|---|---|---|
| state_lifecycle-1 | **Fixed** — every `manager_state` callback goes through one ordered dispatcher that invokes states in emission order without waiting for `Stopped`/`Failed` to be answered | `core.rs:577` (`session_manager` teardown), also `core.rs:382` (`setup_endpoint -> Ok(None)`) and `core.rs:333` (`Failed` in the retry loop) | manager teardown awaits `manager_state(Stopped)` (and `Failed`) inline before `reset_sessions`, handle joins and `endpoint.close()`; a stalled frontend callback pins the manager task | `race_state_lifecycle_shutdown_does_not_wait_for_stalled_stopped_callback`, `race_state_lifecycle_restart_manager_is_not_pinned_by_stalled_stopped_callback`, `race_state_lifecycle_shutdown_interrupting_setup_parks_on_stopped_callback` | `shutdown waited on the stalled ManagerState::Stopped callback …` / `restart_manager pinned behind the stalled ManagerState::Stopped callback …` / `shutdown interrupting a gated setup parked on the Stopped callback …` — 5/5 tries FAIL on each |
| state_lifecycle-2 | **fixed** — teardown no longer raises `end_call`; the controller's `stop_session` arm reports `CallEnded("The session was stopped")` unless a collision replacement took the call over | `core.rs:2872-2881` (`call_controller` Silent), `core.rs:2747` (`call` → `Ok(None)`), `core.rs:2631-2639` (`call_handshake` terminal payload), `state.rs:1213-1219` (`teardown`) | an active call ended by `reset_sessions` (`stop_session`/`set_identity`) takes the same `Silent` path as a user hang-up, so the frontend never receives `CallEnded` | `race_state_lifecycle_stop_session_during_active_call_emits_no_call_ended` | `active call torn down by stop_session emitted no CallEnded …` — every try that reported a result failed at the assertion (TRY 5 FAIL in a dedicated run); one try in one run was reported `TERM` at the same elapsed time (see note) |

Checked and *not* reproduced (see the last section): lost wakeups on
`CallSlot::released`, `start_call`, `reconcile_room_call`, `end_call`; `SessionState`
drop vs. session task; identity-switch gate bypass; post-shutdown
`start_manager`; stale messages across session replacement.

## state_lifecycle-1: manager teardown is pinned by a stalled `ManagerState::Stopped` callback

**Status: Fixed (2026-12-01).** `ManagerStates` (`core/manager_states.rs`) is
a per-manager dispatcher task that invokes each `manager_state` callback in
emission order and parks unanswered ones, so the teardown, the
`setup_endpoint -> Ok(None)` return and the retry loop's `Failed` never wait
for the frontend, and a late `Stopped` can never reach the frontend after
the next iteration's `Starting`/`Active`. `Starting` is still awaited, but only
inside its existing cancellation `select!`. The bounded
`wait_for_runtime_applied` idea below was not needed. Write-up:
[manager-stopped-callback-pins-teardown-2026-12-01.md](../../solutions/runtime-errors/manager-stopped-callback-pins-teardown-2026-12-01.md).

### Where

`TelepathyCore::session_manager` (`core.rs`, teardown block after the main
`select!` loop):

```rust
room_dials.cancel_all();
self.pending_room_admission.cancel_current();
self.callbacks.manager_state(ManagerState::Stopped).await;   // <- unbounded
self.cancel_outbound_connections.notify_waiters();
self.outbound_attempts.write().await.clear();
self.reset_sessions().await;
if let Some(state) = self.room_state.write().await.take() { ... }
for handle in handles { handle.await?; }
endpoint.close().await;
```

The other two `manager_state` emissions inside the manager task are already
raced against cancellation: `Starting` in `setup_endpoint`
(`helpers.rs`, `select! { stop_manager, iteration_cancellation, callback }`)
and `Active` in the publish step (`core.rs:443-451`, spawned and selected against
`stop_manager`/`callback_cancellation`). `Stopped` at `core.rs:577`, `Stopped` at
`core.rs:382` (the `setup_endpoint → Ok(None)` early return) and `Failed` at
`core.rs:333` (the retry loop) are awaited inline. The existing coverage
(`blocked_active_callback_does_not_block_shutdown_after_runtime_is_ready`,
`restart_manager_returns_stopped_when_shutdown_interrupts_setup`) only gates
`Active` and `Starting`.

### Interleaving

1. Manager is `Active`; the frontend's `Stopped` callback is parked (UI thread
   busy, engine tearing down, Dart isolate paused).
2. `TelepathyHandle::shutdown()` cancels `stop_manager`. The manager loop breaks
   `Shutdown`, runs `cancel_all`/`cancel_current`, and enters
   `manager_state(Stopped).await`, where it parks.
3. `shutdown()` (caller side) finishes its own `reset_sessions()` and then
   awaits the manager `JoinHandle` drained from `self.handles`. That handle never
   completes: `cancel_outbound_connections`, `outbound_attempts.clear()`, the
   manager-side `reset_sessions()`, the room teardown (`end_call`/`cancel` on the
   installed room), the per-session handle joins and `endpoint.close()` are all
   ordered after the parked callback. `shutdown complete` is never logged.

The `restart_manager` variant is the same with step 2 replaced by
`restart_manager()`: the superseded iteration parks in `Stopped`, so the loop
never reaches the next `session_manager(runtime)` call; the new endpoint is never
built, `mark_runtime_applied` is never called for the new revision and
`wait_for_runtime_applied` (which has no timeout) never returns. While pinned,
`room_state` is still installed and the previous room controller is still
running, so room audio keeps playing after the user asked for a restart.

The second site reaches the same callback from the *setup* path. When
`stop_manager` is cancelled while `setup_endpoint` is parked on `Starting`, its
biased `select!` takes the cancellation arm and returns `Ok(None)`; the caller
then runs `manager_state(Stopped).await` before returning `Shutdown`. The
existing `restart_manager_returns_stopped_when_shutdown_interrupts_setup` only
passes because its mock answers `Stopped` immediately, so its guarantee ("shutdown
must finish while the [Starting] gate stays closed") stops one statement short.

### Evidence

```
TRY 5 FAIL  race_state_lifecycle::race_state_lifecycle_shutdown_does_not_wait_for_stalled_stopped_callback
  panicked at telepathy-core/tests/core_integration_test/race_state_lifecycle.rs:230:5:
  shutdown waited on the stalled ManagerState::Stopped callback instead of completing teardown:
  reset_sessions, room teardown, handle joins and endpoint close are all ordered after the parked callback

TRY 5 FAIL  race_state_lifecycle::race_state_lifecycle_restart_manager_is_not_pinned_by_stalled_stopped_callback
  panicked at telepathy-core/tests/core_integration_test/race_state_lifecycle.rs:280:5:
  restart_manager pinned behind the stalled ManagerState::Stopped callback: the superseded manager
  iteration cannot finish teardown, so the new runtime revision is never applied

TRY 5 FAIL  race_state_lifecycle::race_state_lifecycle_shutdown_interrupting_setup_parks_on_stopped_callback
  panicked at telepathy-core/tests/core_integration_test/race_state_lifecycle.rs:353:5:
  shutdown interrupting a gated setup parked on the Stopped callback: the
  `setup_endpoint -> Ok(None)` path emits `Stopped` inline before returning `Shutdown`, so a
  stalled frontend pins the manager exactly like the main teardown path
```

(5/5 tries failed for each test, ~3.3s per try; the `wait_entered`
preconditions passed in every try, so the manager really was inside the
`Stopped` callback when the 3s bound elapsed. The two teardown variants were
reproduced in three independent runs.)

### Why it is a bug

`shutdown()` is the backend's own teardown entry point and is typically called
while the Flutter engine is going away — exactly when a `Stopped` callback is
least likely to be serviced. A `Stopped` callback that never returns leaves the
manager task alive forever: the QUIC endpoint stays open (the peer still sees
the user as online), the room controller keeps running, and the Dart side's
`shutdown` future never resolves. `restart_manager()` has no timeout at all, so a
profile change that routes through it hangs the UI. This violates the invariant
the `Active`/`Starting` fixes already established: manager teardown must not
depend on the frontend answering.

### Fix direction

- Deliver `Stopped`/`Failed` the way `Active` is delivered: spawn the callback
  onto a task that is `select!`ed against `stop_manager` (and the iteration
  token for `Stopped`), so the manager task continues teardown regardless.
- Alternatively reorder: run `reset_sessions()`, room teardown, handle joins and
  `endpoint.close()` first, then emit `Stopped` bounded by a timeout.
- Add a bounded wait to `wait_for_runtime_applied` or to `restart_manager` so a
  wedged manager surfaces as `RuntimeManagerStopped`/`RuntimeNotReady` instead
  of hanging the caller.

## state_lifecycle-2: an active call ended by `reset_sessions` emits no `CallEnded`

### Where

- `state.rs` `SessionState::teardown()`: `end_call.notify_one()` then
  `stop_session.cancel()`.
- `core.rs` `call_controller`: both the in-loop `end_call.notified()` arm and
  the `stop_session.cancelled()` arm `break Ok(CallControllerOutcome::Silent)`;
  the `deliver_callback_against_teardown` prelude also returns `Silent`.
- `core.rs` `call()`: `Silent` → `Ok(None)`.
- `core.rs` `call_handshake`: `Ok(None) => None` in `terminal_payload`, so no
  `CallState::CallEnded` is emitted. The comment says the session-stopped path is
  "handled upstream as `HandshakeDispatch::SessionStopped`", but `Ok(())` is
  dispatched as `HandshakeDispatch::Completed` (`perform_call_handshake_dispatch`),
  so nothing upstream emits it either.

### Interleaving

1. A and B have a session; `A.start_call(B)`; both sides emit `Connected`.
2. A calls `stop_session(contact_b)` (the "contact deleted" entry point).
   `remove_desired_contact_infallible` replaces the desired runtime, which
   cancels the current manager iteration; its teardown runs `reset_sessions()`,
   which calls `teardown()` on the session that owns the active call.
3. `call_controller` takes the `end_call` arm (biased ahead of
   `stop_session`), sends a `Goodbye` to B, and breaks `Silent`. `call` returns
   `Ok(None)`; `call_handshake` releases the slot (`release_if_match`) and hides
   the overlay, but emits nothing. B *does* receive `CallEnded(remote = true)`
   from the `Goodbye`, so the two sides disagree.
4. A's frontend has observed `Connected` and nothing else; it stays on the call
   screen (`lib/main.dart` only leaves the call on `CallState_CallEnded →
   stateController.endOfCall()`) while the backend slot is `Idle` and audio is
   stopped. `set_identity` (profile switch) drives the same path.

### Evidence

```
TRY 5 FAIL  race_state_lifecycle::race_state_lifecycle_stop_session_during_active_call_emits_no_call_ended
  panicked at telepathy-core/tests/core_integration_test/race_state_lifecycle.rs:496:5:
  active call torn down by stop_session emitted no CallEnded: the frontend stays in the call
  screen while the slot is Idle and audio is stopped
```

Across four runs (20 tries) the test failed at the assertion in every try that
reported a result (~4.1s per try: session setup, `Connected` on both sides,
`stop_session`, runtime re-applied, slot `Idle`, then the 3s transcript poll finds
no `CallEnded`); the dedicated single-test run ended in `TRY 5 FAIL`. One try,
in one run, was reported `TERM` by nextest at the same ~3.7s elapsed time instead of
`FAIL`; the log shows the same progression up to the restart, so it most likely
reached the same assertion but the process was terminated before the harness
reported. The failure itself is deterministic: every try that reported a result
failed on this exact assertion, and the positive preconditions (both `Connected`
observations, `manager_active` re-notification, slot `Idle`) all converged first.

### Why it is a bug

The `Silent` outcome is correct for a *user* hang-up (`end_call`), where the
frontend initiated the transition. It is wrong when the backend tears the
session down under the call: the frontend never learns the call is over, the
call screen never closes, and a subsequent `start_call` to the same peer shows a
fresh `Connecting` while the stale call UI is still up. The project rule from
`terminal-call-state-before-slot-release` — "any frontend-visible terminal or
cancellation event is emitted only after the resources it frees are actually
released" — presumes the event is emitted at all; here it is not.

### Fix direction

- Distinguish a user hang-up from a backend teardown inside `call_controller`:
  on the `stop_session.cancelled()` arm, return `Err(ErrorKind::SessionStopped)`
  (which `call_handshake` already special-cases) and have the `SessionStopped`
  dispatch emit `CallEnded` after the slot release; or keep `Silent` for the
  `end_call` arm only and return a `Notify`-style outcome for `stop_session`.
- `teardown()` could also skip the `end_call.notify_one()` for sessions whose
  slot is `ActiveDirect`/`RoomCall` so the `stop_session` arm is the one that
  fires, but the explicit outcome in `call_controller` is the robust fix.

### Resolution (2026-12-01)

**Fixed.** `SessionState::teardown` no longer raises `end_call`, which is now reserved for local
hang-ups (scoped to a call-slot generation, see call_negotiation-1). In `call_controller`, the
`stop_session` arm, and the `Connected` delivery race when `stop_session` wins it, send a best-effort
`Goodbye` and, when the session map holds no replacement for the peer, return
`Notify { message: CALL_END_SESSION_STOPPED, remote: false }`. `call_handshake` then emits
`CallEnded("The session was stopped", false)` after releasing the slot. A local hang-up
stays silent, and so does a call whose session a collision winner replaced: the caller
re-drives it on the replacement (`call_lifecycle::redriven_offer_reaches_callee_before_callers_goodbye`
pins that contract). The regression test passes unchanged. See
[Session Teardown Must Report the End of an Active Call](../../solutions/runtime-errors/session-teardown-ends-active-call-silently-2026-12-01.md).

## Checked and not reproduced

- **`CallSlot::released` lost wakeups**: `wait_for_release` uses the correct
  pin → `enable()` → re-check → `await` pattern; every releaser notifies under
  or right after the lock. No lost wakeup found.
- **`start_call` / `reconcile_room_call` / `end_call` lost wakeups**: every
  producer uses `notify_one` (permit-storing) and the consumer re-validates
  `stop_session`, session currency and room generation after waking. The
  `session_inner` `select!` is unbiased, but both arms that can win against
  `stop_session.cancelled()` check `stop_session.is_cancelled()` at entry.
- **`SessionState` drop vs. running session task**: the session task owns an
  `Arc<SessionState>` for its whole lifetime, so `Drop` cannot run while
  `session_outer` is executing; `Drop` only cancels `stop_session`.
- **Identity-switch gate bypass**: `start_call`/`join_room` do not take
  `identity_session_gate`, but the `PreparedSwitchLease` holds the slot as
  `IdentitySwitch`, so they fail with `CallAlreadyActive` instead of starting
  under the old identity. `start_call` while a switch is merely *prepared*
  returns a misleading `CallAlreadyActive`, which is cosmetic.
- **Stale messages across session replacement**: `message_channel` is created
  per `SessionState` in `initialize_session`, so a replacement session cannot
  read the predecessor's receiver.
- **`mark_runtime_applied` check-then-store**: there is a theoretical window
  where an old manager stores a stale `applied_runtime_revision` after a newer
  one was published, but it requires preemption between two adjacent sync
  statements on a multi-thread runtime and could not be forced.

### Design note (no test)

`shutdown()` cancels `stop_manager`, which is never reset, and never clears
`start_session`. A later `start_manager()` on the same handle is therefore a
silent no-op (`start_manager` returns `None` because `start_session.is_some()`),
and `start_manager_and_wait()` returns `RuntimeManagerStopped`. Production
bindings use the non-blocking `start_manager` and wait for `ManagerState::Active`,
which never arrives. This is deterministic and arguably by design (shutdown is
terminal), but worth an explicit error or a documented contract.
