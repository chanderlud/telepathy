# Network race audit — room-media scope

Date: 2026-12-18. Base: `master` @ cbbe3e6e (after the actor refactor, PRs #134–#136).
Scope: `rust/telepathy-core/src/internal/room/` (registry, join, controller) and
`rust/telepathy-core/src/internal/media/` (connections, controls, audio,
call_audio, statistics). Reproductions live in
`rust/telepathy-core/tests/core_integration_test/frontend/parked_callbacks.rs`:

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test \
  --features integration-testing -E 'test(race_audit_room_media)'
```

| ID | Status | Where | Mechanism (one line) | Test | Attempts failed |
|---|---|---|---|---|---|
| room-media-1 | **Confirmed** | `room/controller.rs` `RoomController::run` + `room/join.rs` `RoomJoins::join_controllers` | the controller task awaits the terminal `CallEnded` callback inline after releasing the slot, and `shutdown()` joins that task, so a frontend that stops answering pins `shutdown()` | `race_audit_room_media_shutdown_pinned_by_parked_room_call_ended` | 20/20 (4 runs, one under CPU load) |
| room-media-2 | Suspected | `media/controls.rs` `AudioControls::reset_peer_output_volume(s)` as called from `directory/state.rs` retirement and `runtime/manager/iteration.rs` `serve` | clearing the per-peer volume cache while a room output stream for that peer is open (or before its replacement opens) makes the next `output_volume_for_peer` start at the global volume, silently dropping the contact's saved volume | — | no public observable for the stream multiplier in the time box |

## room-media-1: `shutdown()` waits for the room controller's terminal `CallEnded` callback

**Status:** Confirmed.

**Where.** `rust/telepathy-core/src/internal/room/controller.rs`,
`RoomController::run`: after `drive` returns, `cleanup_room_controller` clears the
room generation and releases the call slot, `completion.send(())` wakes the join,
and then the same controller task awaits
`self.callbacks.call_state(CallState::CallEnded(message, false))`.
`rust/telepathy-core/src/internal/room/join.rs`, `RoomJoins::join_controllers`
awaits every controller `JoinHandle`; `TelepathyHandle::shutdown`
(`internal.rs`) calls it after the manager exit.

**Mechanism.** By the time `CallEnded` is delivered the controller owns no
resource: the input and output tasks are joined, the room generation is cleared
and the slot is `Idle`. The task keeps existing only to deliver an observation to
the frontend, but it is still registered as a resource-owning controller, so
`join_controllers` waits for the frontend to answer it. This is the same shape as
state_lifecycle-1 (`ManagerState::Stopped` pinning teardown), which was fixed by
delivering manager states through a dispatcher the teardown never waits on; the
actor plan's rule is "Track observer tasks separately from resource-owning
tasks" and "Do not make shutdown wait for a frontend to answer the final manager
callback". The direct-call paths (`session/idle.rs`, `session/bootstrap.rs`)
await their terminal `CallEnded` inline in session tasks the manager drain joins,
so they share the shape; that is the session scope's to confirm.

**Trigger.**

1. A room ends with a terminal outcome (here: the input task panics on its first
   read; an input or output stream error or an `open_output` failure take the
   same path). The controller runs `cleanup_room_controller`, releases the slot
   and calls `call_state(CallEnded)`.
2. The frontend does not answer that callback (Dart busy or shutting down).
3. `shutdown()` runs: `stop_manager` cancel, `cancel_unpublished`, manager exit
   and endpoint close all complete, then `join_controllers()` parks on the
   controller task until the callback returns.

**Symptom.** `shutdown()` never returns while the app is closing; the Dart side
awaits it (profile switch / logout), so the UI stays on a closing screen. The
backend has in fact released everything, which the test proves by observing an
`Idle` slot and no room generation before calling `shutdown()`.

**Reproduction.** `race_audit_room_media_shutdown_pinned_by_parked_room_call_ended`
(harness `CallEndedPark`, `panic_input`). Failing assertion:

```
room-media-1: shutdown() must complete while a room controller is parked in its terminal CallEnded delivery
(slot already Idle and room generation cleared); observed: shutdown still pending after 8 s until the callback was released
```

Attempts failed: 20/20 on the final tree — four separate default-profile
runs (5 attempts each), the third with 16 CPU busy-loops saturating the
cores; every try failed with the assertion above after its 8 s bound (an
earlier load run interrupted by the harness also failed its first try). With
the candidate fix the test passes in 0.3 s.

**Fix direction.** Deliver the terminal observation from a task that is not
joined by shutdown (spawn the `call_state(CallEnded)` delivery after
`completion.send(())`, or route it through the manager's callback dispatcher), so
`join_controllers` only ever waits for resource teardown. Keep the ordering:
release first, then the terminal observation, as today.

**Validated against a candidate fix.** Spawning the `CallEnded` delivery from
`RoomController::run` (detached observer task) turns the test green; the change
was reverted.

## room-media-2 (suspected): a contact's saved output volume is dropped when its session is retired

**Where.** `media/controls.rs`: `output_volume_for_peer` creates a missing
entry at the *global* volume ("peers from rooms will not have a cached output
volume"); `set_peer_output_volume` is the only writer of a contact's offset and
is called from Dart solely when the user edits the contact's slider
(`lib/widgets/contacts/contact_widget.dart`). `reset_peer_output_volume(peer)`
runs in `directory/state.rs` when a session is retired and in
`TelepathyHandle::stop_session`; `reset_peer_output_volumes()` runs at every
manager iteration start (`runtime/manager/iteration.rs` `serve`).

**Mechanism.** The user sets Alice to −10 dB → entry {volume −10, multiplier
m(−10)} shared with any stream opened for Alice. Alice's session is replaced
(reconnect mid-room, `restart_manager`, identity switch) → the entry is
removed. The next `setup_output(Alice)` creates a new entry at global volume;
the frontend never re-applies the contact's offset, so Alice plays at global
volume until the user touches the slider again. A stream opened before the reset
keeps its old multiplier and stops following `set_output_volume` (covered by the
unit test `open_streams_follow_global_and_per_peer_volume_until_reset`).

**Why no test.** The multiplier is `pub(crate)` and only observable through
output samples recorded by a custom host in a live two-client room; not forced
within the time box.

**Fix direction.** Key the cache by contact and re-apply the persisted offset on
`output_volume_for_peer` (or have the directory re-apply contact volumes after a
reset), and let an open stream keep following global changes after its entry is
replaced.

## Investigated and ruled out

- `RoomRegistry::end_call(owner)` TOCTOU between `cancel_if_match` and
  `active.read()`: `publish` takes `active.write()` then `pending` in that order
  and re-checks `cancel.is_cancelled()`, so a hang-up lands on exactly one side;
  the slot-generation check protects the read-then-notify window.
- Lost `end_call` wakeup when the controller's `select!` drops a ready
  `Notify::notified()` future: tokio 1.54 forwards a notified-but-dropped
  `Notified` to the next waiter (`drop_notified` → `notify_locked`).
- `PendingRoomJoin::drop` after a failed controller setup removing a
  replacement's admission: owners are compared; covered by the registry unit test.
- `register_controller` after shutdown drained the controller list: shutdown
  cancels unpublished joins before draining and a join installed after the sweep
  sees `stopped`; `register_controller` re-checks cancellation under the lock.
- Same-address `Connection` ABA between an old `Leave` and a new `Join`: the old
  connection stays alive (held by its session) until its `Leave` is queued, so a
  recycled address can only produce a `Join` queued *after* that `Leave`.
- `RoomConnectionRegistry` tombstones hold the removed `Connection`, so the
  address cannot be recycled while a tombstone is pending; a removal between
  `drain_pending` and `take_removed` is still applied.
- Controller map ordering on replacement: `Leave` for an old connection id after
  the peer's new `Join` is rejected as stale; a `Join` arriving while the old
  connection is still installed replaces it and joins the old output bounded.
- Output-task completion without a `Leave`: every `room_handshake` exit queues a
  `Leave`, which the controller matches through `peer_connections` and delivers
  as `RoomLeave` even after the connection entry is gone.
- Per-peer volume reset *while* `setup_output` is opening the device: the
  multiplier is an `Arc<AtomicF32>` shared with the stream; global changes apply.
- `RoomJoins::controllers` keeps a `JoinHandle` per finished controller until
  shutdown (small, bounded by the number of joins; not user-visible).

## Resolution: room-media-1

Fixed by phase 1 of the [fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md#phase-1-no-resource-owner-awaits-the-frontend): every frontend observation goes through one dispatcher owned by the handle (`FrontendEvents`, `internal/frontend_events.rs`), which invokes callbacks in emission order and never makes the emitting task wait for the answer. `shutdown()` flushes the invocations last and never waits for the frontend. See [frontend-callbacks-pin-resource-owners](../../solutions/runtime-errors/frontend-callbacks-pin-resource-owners-2026-12-18.md). The room controller emits its terminal `CallEnded` after cleanup without awaiting it, so `join_controllers` waits only for teardown. Waiting, Connected, RoomJoin and RoomLeave are emitted without waiting and abandoned once the controller's I/O stops; a pending hang-up is checked synchronously before each, as the old race did.

Regression tests: `race_audit_room_media_shutdown_pinned_by_parked_room_call_ended` (passes unchanged; its sanity check relies on the dispatcher finishing a delivery after `shutdown()`) and `frontend_events_parked_frontend_holds_no_call_room_or_shutdown`.
