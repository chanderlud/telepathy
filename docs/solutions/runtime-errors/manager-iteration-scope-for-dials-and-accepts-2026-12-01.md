---
title: Dials and Accepts Must Not Publish a Session After Their Manager Iteration Is Torn Down
date: 2026-12-01
category: docs/solutions/runtime-errors/
module: telepathy-core session manager
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "`restart_manager()` never returns after a reconnect or settings change"
  - "`stop_session()` for a deleted contact never applies its runtime revision, and a live session for that contact appears"
  - "`shutdown()` hangs while a slow `session_status` or `get_contact` callback is in flight"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - session-manager
  - direct-dial
  - incoming-accept
tags: [session-manager, teardown, direct-dial, incoming-accept, notify_waiters, cancellation, ghost-session]
---

# Dials and Accepts Must Not Publish a Session After Their Manager Iteration Is Torn Down

Findings: [manager_dials-1 and manager_dials-2](../../findings/2026-12-01-core-race-hunt/manager_dials.md),
[session_collision-1 and session_collision-2](../../findings/2026-12-01-core-race-hunt/session_collision.md).

## Problem

Every direct dial (`open_session`), room dial (`open_room_session`) and incoming
accept (`accept_incoming_session`) runs on a task the manager iteration spawns and
later joins in its teardown. The teardown drains `session_states` with
`reset_sessions()` and then joins those tasks. Two tasks could publish a session
after that drain:

- A direct dial awaits its `Connecting` callback (a Flutter call) before it
  starts listening on `cancel_outbound_connections`. The teardown signals that
  `Notify` with `notify_waiters()`, which stores no permit, so a dial still in
  the callback never sees it, connects, and publishes a session.
- An incoming accept only raced cancellation during the QUIC handshake. A
  `get_contact` lookup that was still running when the teardown started
  resumed after the drain and published a session.

The published session ran `session_outer` on a torn-down iteration. The teardown
was joining that same task, so it never finished: `restart_manager()`,
`stop_session()` (which replaces the desired runtime) and `shutdown()` hung, and
the UI showed a connected session on a dead endpoint.

## Fix

> **Update (2026-12-18).** `stop_session()` no longer replaces the desired
> runtime: removing a contact retires only that peer. Dial, accept and room
> workers now race a per-peer token alongside the iteration scope, and `admit`
> refuses a cancelled one. See
> [contact-removal-replaced-the-runtime](contact-removal-replaced-the-runtime-2026-12-18.md).
>
> **Update (2026-12-22).** The `get_contact` lookup is gone, so an accept no longer waits
> for the frontend before it publishes. The check under publication stays. See
> [core-decides-who-may-open-a-session](core-decides-who-may-open-a-session-2026-12-22.md).

- `session_manager` creates `iteration_scope`, a child of the runtime's
  `CancellationToken`, and cancels it as the first teardown step. It is
  therefore cancelled by a runtime replacement, by the teardown, and (via the
  `stop_manager` check below) by `shutdown()`.
- Every dial and accept task receives the scope. `open_session` selects on it
  (`biased;`) in place of `cancel_outbound_connections.notified()`; a token is
  observed even by a task that starts waiting after it was cancelled.
- `initialize_session` takes the scope and checks it, together with
  `stop_manager`, right after acquiring the `session_states` write lock and before
  any insert. On a cancelled scope it closes the connection and returns without
  publishing.

## Why this works

`reset_sessions()` drains the map under the same write lock, and the scope is
cancelled before the drain. A publishing task either takes the lock first (its
session is drained and torn down with the rest, so its task exits and the join
completes) or takes it after the drain and sees the cancelled scope. Deferred
collision candidates already re-check that their predecessor is still in the
map, which the drain also invalidates. Checking the token after the last
`await` (rather than at the call site) matters because `initialize_session`
itself awaited `get_contact` before taking the lock.

## Prevention

- A task the manager iteration joins must re-validate that iteration under the
  lock it publishes with, after its last `await`. A check before an `await` is a
  TOCTOU window.
- Do not use `Notify::notify_waiters()` as a cancellation signal for tasks that may
  not be waiting yet. Use a `CancellationToken` (or `notify_one`, which stores a
  permit).

## Test coverage

- `race_manager_dials_parked_connecting_dial_survives_manager_teardown`
- `a_session_whose_scope_was_cancelled_is_not_published` in `rust/telepathy-core/src/engine/directory/tests/task/answers.rs`, for an accept
  that reaches publication after its iteration ended
