---
title: Core race hunt — room_controller
date: 2026-12-01
module: telepathy-core
tags: [race-condition, room-controller, join_room, end_call, call-slot, integration-tests]
problem_type: race-condition
---

# Core race hunt: room_controller

Scope: rust/telepathy-core/src/internal/core.rs (pending admission helpers,
room_handshake, room_controller, admission registry, PendingRoomJoinGuard),
RoomState, RoomConnectionRegistry, and the join_room / end_call paths in
internal.rs. Reproductions live in
rust/telepathy-core/tests/core_integration_test/room/join_races.rs.

Resolution status (2026-12-01, branch `codex/race-fix-room-join`):
room_controller-1, -2 and -3 (both variants) share one root cause and are
**fixed**. A room join between slot acquisition and `RoomState` publication had
no teardown handle the public API could reach. Write-up:
[unpublished-room-join-cancellation-2026-12-01.md](../../solutions/runtime-errors/unpublished-room-join-cancellation-2026-12-01.md).
room_controller-4 was left documented and is fixed since 2026-12-27, see
[its write-up](../../solutions/runtime-errors/room-leg-drops-the-next-rooms-trigger-2026-12-27.md).
room_controller-5 is refuted for the controller maps; the registry half was
fixed under protocol_transport-3.

| ID | status | location | mechanism | test | observed failure |
|---|---|---|---|---|---|
| room_controller-1 | **Fixed** — end_call cancels the join's per-join token, stored in the pending admission | internal.rs:428 end_call + internal.rs:503 join_room_with_operation (slot owned, RoomState not published) | end_call resolves a RoomCall owner to a teardown handle at observation time; before publication there is none, so the hang-up is a silent no-op and the join completes | race_room_controller_end_call_during_pre_publication_join_is_dropped | FAIL 20/20 tries (2 runs x 10 with --retries 9, the second under 40-way CPU load; the earlier 5/5 run agrees): "end_call during the pre-publication join window must cancel the in-flight join: room_generation=Some(1) slot=RoomCall" |
| room_controller-2 | **Fixed** — a drop guard cancels the join and releases the slot if no controller was spawned; the join yields after setup_call | internal.rs:513-608 join_room_with_operation (drop at the first yield, ready_receiver) | a dropped join future orphans its controller with no teardown signal; the slot stays RoomCall with no room until the orphan finishes setup_input | race_room_controller_dropped_pre_spawn_join_leaks_room_call_slot | FAIL 20/20 tries (2 runs x 10 with --retries 9, the second under 40-way CPU load; the orphan parked in open_input on every try): "a dropped pre-spawn join_room must release the RoomCall slot: orphan_parked_in_input_open=true slot=RoomCall ... slot_after_gate_release=Some(Idle)" — retry rejected with CallAlreadyActive while parked; slot Idle only after the gate is released. The pre-gate revision flaked (2 FAIL / 1 PASS under load). |
| room_controller-3 | **Fixed** (both variants; pre-spawn now confirmed) — shutdown cancels the pending join after stop_manager; the join's token survives the manager teardown taking the admission (CI-only interleaving caught by the system test) | internal.rs:771 shutdown + core.rs:576-585 manager teardown vs. join_room publication | shutdown never signals a controller that has not published: the manager teardown takes room_state (None) and finishes, then shutdown awaits the controller, which publishes a room after shutdown began and runs until the user hangs up | race_room_controller_shutdown_never_returns_while_join_controller_is_in_setup, race_room_controller_shutdown_during_pre_spawn_join_publishes_no_room (pre-spawn) | FAIL 10/10 tries: `shutdown()` still pending after the 8 s bound, with the join returning `Ok` and room generation `Some(1)` |
| room_controller-4 | **Fixed** 2026-12-27 (confirmed by a unit test) | core.rs:3045 / 3092 / 3906 discard_stale_room_start_call | the post-loop drain of SessionState::start_call is not generation-scoped; a rejoin trigger that fires while the previous generation's handshake is still exiting is consumed | — | not reproduced (the 1s reconcile tick masks it) |
| room_controller-5 | **refuted** for the controller maps; the RoomConnectionRegistry half is **fixed** as protocol_transport-3 | core.rs:3437 connections.contains_key(&connection_id), 3549 peer_connections | maps keyed by Connection::stable_id (heap address) inherit the ABA recorded in protocol_transport.md; a recycled address makes a fresh Join look like a duplicate and get Aborted | — | not reproducible via the API |

## room_controller-1: end_call is a silent no-op while join_room owns the RoomCall slot before RoomState exists

Location: rust/telepathy-core/src/internal.rs — TelepathyHandle::end_call (owner
resolution) and TelepathyHandle::join_room_with_operation (acquire → setup_call →
handle lock → spawn → ready → publish).

Interleaving:

1. join_room_with_operation passes await_runtime_applied, claims the slot with
   try_acquire_with_snapshot(RoomCall) and installs the pending admission
   (internal.rs:513-531). From here on the slot is RoomCall, but room_state is
   still None.
2. join_room awaits setup_call (internal.rs:574). The test parks it there on the
   InputSampleRateGate hit inside host.input_sample_rate; DeviceSelectionProbe
   confirms the hit, so the slot is provably owned and RoomState provably absent.
3. The user hangs up: end_call (internal.rs:428) snapshots the slot (RoomCall,
   direct_peer None), finds end_audio_test None and room_state None, has no
   direct_peer, logs "end_call failed to end anything" and returns.
4. The gate is released; the join spawns its controller, publishes RoomState,
   publishes the admission, and delivers CallState::Waiting. The user is in a
   room they already left.

Why it is a bug: the public hang-up has no effect on an in-flight join. The UI
shows a connecting room with a hang-up button; pressing it does nothing and the
room then connects. The only cancellation path for a pre-publication join is the
private operation token, which end_call never touches. The same gap is what
makes room_controller-2 unrecoverable through the public API.

Evidence: see "Observed output" at the end of this document.

Fix direction: give end_call a handle for an unpublished RoomCall owner. The
PendingRoomAdmissionRegistry already keys the exact CallSlotSnapshot; carry a
per-join CancellationToken in PendingRoomAdmission that join_room_with_operation
selects on at every pre-publication await (releasing the slot and finishing the
admission exactly like the operation branches do), and have end_call cancel it
when the snapshot matches the registry owner.

Resolution: **fixed** as suggested. `join_room_with_operation` derives
`join_cancel = operation.child_token()`, stores it in `PendingRoomAdmission` and
uses it in place of `operation` for every later step and for the controller.
`end_call` calls `cancel_pending_room_join(owner)` before it reads `room_state`
(the join writes `room_state` before removing its admission, so one of the two
is always found), then waits for the bounded slot release as usual. The join also
yields after `setup_call` and re-checks the token, so a hang-up during the device
query releases the slot without spawning a controller. The test passes. It takes
about 6 s because it holds the device gate until `end_call` returns, so
`end_call` runs out its 5 s bounded wait for the release.

## room_controller-2: a dropped join_room future orphans its controller and holds the RoomCall slot hostage

Location: rust/telepathy-core/src/internal.rs:513-608 (join_room_with_operation),
core.rs:3120-3125 and 3253-3262 (controller exits that release the slot only
after setup_input).

Interleaving:

1. join_room_with_operation claims the slot and installs the admission, then
   calls setup_call (internal.rs:574). The test parks it there on the
   InputSampleRateGate inside host.input_sample_rate.
2. The caller drops the future (here: task abort). Because setup_call blocks
   synchronously, the abort can only take effect when the poll returns, and the
   same poll runs setup_call to completion, allocates the generation, takes the
   handle lock and spawns the controller before it first returns Pending at
   ready_receiver (internal.rs:654). The runtime drops the join future there.
3. The controller is now orphaned inside setup_input. Its teardown signals are
   end_sessions, operation and end_call; a dropped caller fires none of them.
   It only releases the slot after setup_input returns and ready_sender.send
   fails (the publication_received == false exit, core.rs:3258). The test
   wraps the harness host in a local InputOpenGatedHost whose open_input parks
   on an InputOpenGate (a Condvar gate, same pattern as InputSampleRateGate,
   because AudioHost is synchronous) and waits on that entry as a positive
   condition (pin+enable Notify wait, 8 s bound). setup_input is the only
   open_input caller before publication, so the orphan is deterministically
   parked inside its input setup, holding the slot, while the user acts.
4. During that window end_call finds a RoomCall owner with no room_state
   (room_controller-1) and returns; a retried join_room fails with
   CallAlreadyActive. Both are observed while the orphan is parked.
5. The gate is released and the test bound-waits (8 s) for the slot to become
   idle; it does so within milliseconds, so the leak is bounded by the
   orphan's setup_input exactly as the mechanism predicts.

Why it is a bug: cancelling a join (caller timeout, select! cancellation, task
abort) leaves the call slot owned by a controller nobody can talk to for as long
as the input device takes to open. An immediate retry — the natural user action
after a cancelled join — is rejected with CallAlreadyActive. The window is
bounded (a permanent leak is not reachable through the public API, since the
pre-spawn window has no externally reachable yield point), but on a slow input
device it is long enough to be user-visible, and nothing short of waiting
clears it.

Why the pre-gate revision flaked: before the input gate existed nothing parked
the orphan once the InputSampleRateGate was released, and the mock open_input
completes in microseconds. On an idle machine the orphan finished setup_input,
failed its ready handshake and released the slot before the test snapshotted
it (slot Idle, retry Ok: the test PASSED); under load the orphan was still in
setup_input at the snapshot (the test FAILED). In a unified run of all race
tests on a loaded machine it failed on tries 1-2 and passed on try 3 (nextest:
"1 passed (1 flaky)"). The assertions raced the orphan's progress. With the
gate the orphan is held inside setup_input until the test has observed the
entry, so every try fails with the same assertion (20/20 across two runs).

Evidence: see "Observed output" at the end of this document: 2 runs x 10
tries (--retries 9), 20/20 FAIL, every try with the identical assertion text
(orphan_parked_in_input_open=true, slot RoomCall,
slot_after_gate_release=Some(Idle)); the second ran with 40 CPU busy-loops in
the background. The log also shows the finding-1 path firing twice
("end_call failed to end anything" with the slot in RoomCall) and the orphan's
"room_state_take_skipped_stale_generation" cleanup arriving only after the
gate was released, i.e. after the retry was rejected.

Fix direction: give the controller a cancellation token owned by a Drop guard
in join_room_with_operation (cancel on drop unless ownership was explicitly
handed off), or make the controller treat a dropped ready_receiver /
publication_sender as teardown before it enters setup_input, so a dropped join
tears its orphan down immediately.

Resolution: **fixed** with a drop guard. `UnpublishedRoomJoinGuard` cancels
`join_cancel` when the join future is dropped before publication. If the
controller has not been spawned yet, the guard also releases the slot
(`release_if_match`, generation safe). After the spawn, the controller's existing
`operation` branches tear it down. The guard is disarmed at publication. The
test's abort lands while `setup_call` is blocked; the abort only takes effect at
the join's next yield point. Before the fix that point was `ready_receiver`,
after the controller spawn. The join now yields right after `setup_call`, so the
aborted future is dropped before any controller exists: the slot is idle at once,
`open_input` is never entered and the retry succeeds. That yield also covers a
caller timeout that elapses during the device query.

## room_controller-3: shutdown never returns while a room controller is in setup (post-spawn variant confirmed)

TelepathyHandle::shutdown (internal.rs:771) runs TelepathyCore::shutdown
(stop_manager.cancel + reset_sessions), then drains the handle list and awaits
the manager and every room controller. The manager's teardown (core.rs:576-585)
takes room_state and cancels it. A join that already passed await_runtime_applied
never looks at stop_manager again, and the controller's only teardown signals are
end_sessions, operation and end_call.

Two interleavings:

- Post-spawn (controller inside setup_input, join at ready_receiver): shutdown
  drains both handles; the manager teardown takes room_state (None), finishes;
  shutdown then awaits the controller. The gate releases, the controller reports
  ready, the join publishes RoomState, the controller delivers Waiting and waits
  forever. shutdown never returns and the input device stays open.
- Pre-spawn (join inside setup_call): shutdown completes because the controller
  handle is not in the list yet; the join then spawns a controller after shutdown
  returned and publishes a room no manager will ever reconcile.

Reproduced (post-spawn variant) by `race_room_controller_shutdown_never_returns_while_join_controller_is_in_setup` in
`room/join_races.rs`, using the input-open gate that file defines
(`InputOpenGatedHost`):
1. The join parks in `setup_call` on the `InputSampleRateGate` (observed through
   the `DeviceSelectionProbe`); the slot is `RoomCall` and no `RoomState` exists.
2. The gate is released; the same poll spawns the controller and parks the join at
   `ready_receiver`.
3. The controller parks inside `setup_input` -> `open_input` on the `InputOpenGate`
   (observed as a positive condition).
4. `shutdown()` is called on a second task. The test waits until the manager task has
   exited (its `start_session` receiver is dropped), which is after the manager teardown
   took `room_state` (still `None`) and shutdown is blocked on the controller;
   only then is the input gate opened.
5. The controller reports ready, the join publishes `RoomState` (generation 1) and returns
   `Ok`, the controller delivers `Waiting`, and nothing ever cancels it.

Every step is gated on an observed condition; every bound is 8 s and exists only so the
hang surfaces as the test's own assertion instead of nextest's slow timeout.

Why an earlier cut was flaky: it gave the spawned `shutdown()` a single scheduler
turn before opening the input gate (4 of 5 tries failed, one passed in 0.47 s). When
shutdown had not started yet the controller published first, the manager teardown then
found the published room and cancelled it, and shutdown completed. Waiting for the
manager task to exit removes that ordering hole; the test then failed 10/10.

The pre-spawn variant (the join still inside `setup_call` when shutdown runs:
shutdown returns, then the join spawns a controller after shutdown returned and
publishes a room no manager will ever reconcile) was not reproduced during the
hunt. It is now reproduced by
`race_room_controller_shutdown_during_pre_spawn_join_publishes_no_room`. The join
parks in `setup_call` on the `InputSampleRateGate`, `shutdown()` runs to completion,
then both gates are released. Without the fix the join returns `Ok`, publishes
room generation 1 and opens the input device after shutdown returned (see
Observed output).

Fix direction: join_room_with_operation should
select on stop_manager at each pre-publication await (as wait_for_runtime_applied
already does) and the controller should treat stop_manager as a teardown signal.

Resolution: **fixed** for both variants. `TelepathyCore::shutdown` cancels
`stop_manager` and then the pending join's `join_cancel`. The controller already
tears down on that token, and the join checks it at every pre-publication step.
A join that installs its admission after shutdown's sweep checks `stop_manager`
right after installing. Both sides go through the registry mutex, so one of them
always sees the other. In the post-spawn variant shutdown now returns as soon as
the controller's input open completes. In the pre-spawn variant shutdown still
returns without waiting for the join, which it cannot reach: the join's future
belongs to its caller. The join then returns without spawning a controller or
publishing a room. The selects observing the token are not `biased`, so a
cancellation that lands in the same poll as a ready future can let one more step
run. Every such step is followed by an explicit `is_cancelled()` check before
publication, so no room is published.

## room_controller-4: start_call drain is not generation-scoped (suspected)

room_handshake and abandon_room_handshake end with discard_stale_room_start_call
(core.rs:3045, 3092, 3906), which consumes any stored start_call permit on the
session. The reconcile drain beside it checks the generation; the start_call
drain does not. If join_room for generation N+1 notifies start_call while the
generation-N handshake is still between its cancel/Goodbye exit and the drain,
the N+1 trigger is eaten. The existing test
stale_room_goodbye_during_rejoin_negotiation_survives_until_peer_affirms works
around exactly this ("the rejoin's trigger must wait for the session to reach its
idle loop"). Not reported as confirmed because reconcile_room_dials rearms a
non-admitted session every tick (core.rs:640-650, first rearm immediate), so the
mesh still forms within ~1s; the user-visible effect is a delayed leg, not a
wedge. The window is also narrow: cancel.cancelled() fires at the start of
cleanup_room_controller, well before the slot is released, so the drain normally
precedes any rejoin's notify. Fix direction: tag the permit with the room
generation the same way reconcile_room_call is tagged.

Assessment (2026-12-01): **not fixed; mitigated by design.** Both drain sites
(`room_handshake`'s exit and `abandon_room_handshake`) call
`request_room_reconcile()` right after the drain. The `abandon_room_handshake`
doc comment already says the discarded permit "may belong to a newer
generation". That reconcile pass re-dials any member of the live room that is
not admitted through the generation-tagged `reconcile_room_call`. The first
rearm for a new generation is immediate, and later ones follow
`room_dial_backoff`, which starts at about 100 ms. So an eaten trigger costs
at most one backoff step; the leg is not lost. Fixing it properly would mean
generation-tagging `SessionState::start_call`, which direct calls share and
which the call_negotiation fixes are changing in parallel. That is not a
small, safe change for this branch.

Reassessment (2026-12-27): the `start_call` drain is gone, because a start permit now names
its call. The reconcile drain beside it, which this section called generation-checked, was
not: it dropped the permit and the generation of any room. The mitigation was also weaker
than one 100 ms step, because the re-arm backoff never started over and could be at 30
seconds. Both are fixed as MS-ROOMS-05 and MS-ROOMS-06 of the
[mutation and stress campaign](../2026-12-27-mutation-stress-campaign/rooms.md).

## Refuted hypotheses

- Lost wakeup on room_reconcile (hypothesis 2): request_room_reconcile uses
  notify_one, which stores a permit when no waiter is registered, and the manager
  loop creates a fresh notified() future per select! iteration (core.rs:512).
- PendingRoomAdmissionRegistry left installed by a stale snapshot (hypothesis 3):
  install() replaces unconditionally and allows()/negotiation_for() require an
  exact CallSlotSnapshot match, so a stale entry is inert until the next install.
- PendingRoomJoinGuard losing buffered Joins (hypothesis 6): the guard only
  handles Join messages (Aborted); the handshake's admission select is biased on
  stop_session and the room cancel token, which cleanup cancels first, so the
  guard is a fallback; dropped Leave messages are harmless.
- RoomConnectionRegistry removed-set growth (hypothesis 5): the registry is
  created per room_controller call, so growth is bounded by one room's churn.
  The stable_id ABA is recorded by the protocol_transport hunt.
- Controller id maps under stable_id reuse (room_controller-5): `connections` holds
  each `RoomConnection` (and so its `Connection`) while its id is a key, so
  `contains_key` can only match the same live connection. A `peer_connections`
  value whose connection was dropped can only alias a new connection in a
  replace-with-nothing path that is a no-op. A `Leave` carries the id of a
  connection that the handshake keeps alive until the `Leave` is queued; the
  controller channel is FIFO, so the `Leave` is processed before any `Join`
  from a connection that could reuse that address. The ABA is real only in
  `RoomConnectionRegistry`'s permanent tombstones, fixed under
  protocol_transport-3.
- Output task ending on a full kanal channel: setup_output uses an unbounded
  channel, try_send only fails when the receiver is dropped.

## Observed output

Command (from the worktree's rust/ directory), run twice with the gated
revision (10 tries per test each):

    CARGO_TARGET_DIR=/home/coder/.codex/worktrees/core-network-race-hunts/target-room_controller \
      cargo nextest run -p telepathy_core --test core_integration_test --features integration-testing \
      -E 'test(race_room_controller)' --no-fail-fast --retries 9

Run 1: idle machine (02:50 UTC). Run 2: same command while 40 `yes >/dev/null`
busy-loops saturated the CPUs (02:51 UTC), i.e. the condition under which the
pre-gate revision flaked. Result for both runs: 2 tests run, 0 passed, 2
failed; every one of the 10 tries per test failed with the same assertion (no
PASS, no TMT, no flaky retry; per-test wall time 0.26-1.04 s).

    TRY 10 FAIL [   0.263s] (1/2) telepathy_core::core_integration_test race_room_controller::race_room_controller_end_call_during_pre_publication_join_is_dropped
    TRY 10 FAIL [   0.274s] (2/2) telepathy_core::core_integration_test race_room_controller::race_room_controller_dropped_pre_spawn_join_leaks_room_call_slot
    Summary [   3.806s] 2 tests run: 0 passed, 2 failed, 138 skipped

    TRY 10 FAIL [   0.539s] (1/2) telepathy_core::core_integration_test race_room_controller::race_room_controller_end_call_during_pre_publication_join_is_dropped
    TRY 10 FAIL [   0.650s] (2/2) telepathy_core::core_integration_test race_room_controller::race_room_controller_dropped_pre_spawn_join_leaks_room_call_slot
    Summary [   6.031s] 2 tests run: 0 passed, 2 failed, 138 skipped

room_controller-1 — race_room_controller_end_call_during_pre_publication_join_is_dropped
(20/20 FAIL; panic at race_room_controller.rs:142 — the line moved from 137
because the file's import block grew; the test body is unchanged):

    2026-12-01T02:50:26.671198Z  WARN telepathy_core::internal: end_call failed to end anything
    thread 'race_room_controller::race_room_controller_end_call_during_pre_publication_join_is_dropped' panicked at
    telepathy-core/tests/core_integration_test/race_room_controller.rs:142:5:
    end_call during the pre-publication join window must cancel the in-flight join:
    room_generation=Some(1) slot=CallSlotSnapshot { state: RoomCall, direct_peer: None, generation: 1 } states=[]

(Some tries capture states=[Waiting] instead of states=[] depending on when
the Waiting callback lands; room_generation and slot are identical either way.)

room_controller-2 — race_room_controller_dropped_pre_spawn_join_leaks_room_call_slot
(20/20 FAIL; panic at race_room_controller.rs:480; the assertion text is
byte-identical on all 20 tries):

    2026-12-01T02:50:26.876431Z  WARN telepathy_core::internal: end_call failed to end anything            <- slot RoomCall, no room_state; orphan parked in open_input
    2026-12-01T02:50:26.877347Z  INFO room.controller{room.generation=1 room.hash=None}: telepathy_core::internal::helpers: event="room_state_take_skipped_stale_generation" room.generation=1   <- orphan cleanup, after the gate release
    2026-12-01T02:50:26.887837Z  WARN telepathy_core::internal: end_call failed to end anything            <- settle-phase end_call, slot already Idle
    2026-12-01T02:50:26.889866Z  INFO telepathy_core::internal: shutdown complete
    thread 'race_room_controller::race_room_controller_dropped_pre_spawn_join_leaks_room_call_slot' panicked at
    telepathy-core/tests/core_integration_test/race_room_controller.rs:480:5:
    assertion `left == right` failed: a dropped pre-spawn join_room must release the RoomCall slot:
    orphan_parked_in_input_open=true slot=CallSlotSnapshot { state: RoomCall, direct_peer: None, generation: 1 }
    slot_after_gate_release=Some(CallSlotSnapshot { state: Idle, direct_peer: None, generation: 1 })
      left: RoomCall
     right: Idle

(`orphan_parked_in_input_open=true` is the gate observation; the slot snapshot
was taken right after it, before end_call and the retry, so the slot was
RoomCall while the orphan was provably parked inside setup_input. The retry
was rejected with CallAlreadyActive before the gate was released — its
assertion, "a retry after the dropped join must acquire the slot", would fail
once the first passes. `slot_after_gate_release=Some(Idle)` is the bounded wait
after the release: the orphan finished setup_input, failed its ready handshake
and released the slot within milliseconds, so the leak is bounded by
setup_input.)

Note on the first attempt at room_controller-1: an earlier revision polled the
join future on the test task via join!, so the gate blocked the test task itself
and nextest reported TRY 1 TMT [60.109s]. The current revision spawns the join
on its own task; the timeout is gone and the failure is the assertion above.

race_room_controller_shutdown_never_returns_while_join_controller_is_in_setup (10/10 tries, --retries 9):

    TRY 10 FAIL [   8.625s] (1/1) telepathy_core::core_integration_test race_room_controller::race_room_controller_shutdown_never_returns_while_join_controller_is_in_setup

    panicked at telepathy-core/tests/core_integration_test/race_room_controller.rs:635:5:

    BUG room_controller-3: shutdown() never returned while a room controller was parked in setup_input; join outcome: Ok: the join completed; room generation after shutdown began: Some(1); slot while parked: CallSlotSnapshot { state: RoomCall, direct_peer: None, generation: 1 }

race_room_controller_shutdown_during_pre_spawn_join_publishes_no_room (pre-spawn
variant, added on `codex/race-fix-room-join`), run against the unfixed production
code with the new test file (`--retries 2`, 3/3 tries FAIL, same assertion each time):

    TRY 3 FAIL [   8.584s] (3/4) telepathy_core::core_integration_test race_room_controller::race_room_controller_shutdown_during_pre_spawn_join_publishes_no_room
    panicked at telepathy-core/tests/core_integration_test/race_room_controller.rs:744:5:
    a join interrupted by shutdown must not spawn a controller or publish a room after shutdown returned: room_generation=Some(1) input_opened=true states=[Waiting]

The same run re-confirmed the three original reproductions on the unfixed code
(3/3 FAIL each, identical assertions to the ones above).

After the fix (same command, default profile):

    PASS [   0.871s] race_room_controller_shutdown_during_pre_spawn_join_publishes_no_room
    PASS [   0.934s] race_room_controller_dropped_pre_spawn_join_leaks_room_call_slot
    PASS [   0.943s] race_room_controller_shutdown_never_returns_while_join_controller_is_in_setup
    PASS [   6.159s] race_room_controller_end_call_during_pre_publication_join_is_dropped
    Summary [   6.162s] 4 tests run: 4 passed, 138 skipped
