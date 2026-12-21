---
title: Network race audit — call-video findings
date: 2026-12-18
module: telepathy-core
tags: [race-condition, call-controller, statistics, call-slot, video-sessions]
problem_type: race-condition
---

# Network race audit: call-video

Scope: `rust/telepathy-core/src/internal/call/` (`slot.rs`, `port.rs`, `chat.rs`,
`controller/mod.rs`) and `rust/telepathy-core/src/internal/video/` (`mod.rs`,
`call/mod.rs`, `transport/mod.rs`, `platform/mod.rs`), audited on `master` @ `cbbe3e6e`
(after the actor refactor, PRs #134–#136). Tests live in
`rust/telepathy-core/tests/core_integration_test/race_audit_call-video.rs`.

| ID | Status | Where | Mechanism | Test |
|---|---|---|---|---|
| call-video-1 | Confirmed | `call/controller/mod.rs` `run_direct_call` → `audio.stop().await` → `media/call_audio.rs` `stop` → `media/statistics.rs` `statistics_collector` | the statistics collector awaits the frontend's `post` inline, so a stalled post keeps it from observing its cancellation; the call's teardown joins it before releasing the slot | `race_audit_call_video_parked_statistics_post_pins_call_teardown` |

## call-video-1: a parked statistics `post` pins the call teardown — slot never released, no `CallEnded`

**Status: Confirmed.**

### Where

`DirectCalls::run_direct_call` (`call/controller/mod.rs`) runs `video.shut_down()`
and then `audio.stop().await?` before returning to `call_handshake`, which releases
the call slot (`release_if_match(expected_active)`) and only then emits
`CallEnded`. `CallAudio::stop` (`media/call_audio.rs`) cancels the collector and
awaits `statistics`. `statistics_collector` (`media/statistics.rs`) is a
`select!` over `cancel.cancelled()` and `update_interval.tick()`, but the tick arm
awaits `callback.post(...)` inline, and after the loop it awaits a final
`post(Statistics::default())`. Nothing races those two awaits against the
cancellation, so a frontend that stops answering `post` keeps the collector task
alive indefinitely.

### Mechanism

The call controller already guards its own frontend delivery:
`Connected` goes through `deliver_callback_against_teardown_with` and `CallEnded`
is emitted only after the slot is released. The statistics callback is the one
frontend observation that still sits *inside* the critical section between
"controller exited" and "slot released". While it is parked:

* the slot stays `ActiveDirect` for the peer, so `start_call`/`join_room` fail
  with `CallAlreadyActive` and `end_call` can only time out;
* `CallEnded` is never emitted, so the frontend stays on the call screen for a
  call whose controller is gone and whose audio workers have stopped;
* the input/output device helpers are dropped only after the join, so the device
  streams stay open;
* `shutdown()` cannot finish: the session task is one of the iteration workers
  the manager teardown joins, so the same stall pins `shutdown` and
  `restart_manager` — the class of failure `state_lifecycle-1` fixed for
  `manager_state(Stopped)`.

`TelepathyHandle::end_call` documents the window ("a controller parked on a
stalled frontend callback … would otherwise keep the slot non-idle forever") and
bounds only its own return with `END_CALL_SLOT_RELEASE_TIMEOUT`; the backend
ownership it describes is still leaked.

### Trigger

1. Alice and Bob are `Connected`.
2. Alice's frontend stops servicing `statistics_callback().post` (engine tearing
   down, isolate paused). Her collector parks inside `post`.
3. Bob hangs up. Alice's `call_controller` reads the `Goodbye`, breaks with
   `Notify { remote: true }` and returns. `run_direct_call` closes the port,
   stops video, then awaits `audio.stop()` → `statistics` — parked.
4. Alice's slot stays `ActiveDirect`; no `CallEnded`; her UI is stuck on the
   call and her next dial is refused with `CallAlreadyActive`.

### Symptom

After the peer hangs up, the user never leaves the call screen, and every later
call to anyone fails with "a call is already active" until the app is restarted.
If the app is shutting down, `shutdown()` never returns.

### Reproduction

`race_audit_call_video_parked_statistics_post_pins_call_teardown` (nextest,
default profile, `retries = 4`): arms a statistics park on Alice, waits until
her collector is inside `post`, has Bob hang up, waits for Alice's
`call_controller_result` log line, then requires `CallEnded` and an idle slot
within 3 s. Fails on the assertion

```
call-video-1: alice must observe CallEnded after bob hung up even while her frontend
stops answering statistics posts; observed [Waiting, Connected], slot Some(ActiveDirect)
```

Attempts failed: 20/20 (three clean runs and one with all 20 cores saturated, five
attempts each, `TRY 5 FAIL` every time, ~3.9 s per attempt).

### Fix direction

Make the collector's frontend delivery abandonable: race each `post` (and the
final `Statistics::default()` one) against `cancel.cancelled()` inside
`statistics_collector`, or have `CallAudio::stop` join the statistics task only
after a bounded/abandonable wait, so the slot release and `CallEnded` never depend
on the frontend answering a statistics post. The device helpers should be dropped
before that join as well so the microphone closes promptly.

**Validated against a candidate fix:** wrapping the collector's two `post` awaits
in `select! { biased; _ = cancel.cancelled() => {}, _ = callback.post(..) => {} }`
turns the test green; reverted with `git checkout -- rust/telepathy-core/src/internal/media/statistics.rs`.

End to end:
`system-tests/tests/test_race_audit_scenarios.py::test_race_audit_call_teardown_not_pinned_by_parked_statistics_post`
runs `race_audit_call_teardown_not_pinned_by_parked_statistics_post.yaml`: two
CLIs in network namespaces, with Alice parking her statistics callback through
the `statistics` stall this audit added to `telepathy-cli`. Bob hangs up and
Alice must then observe `CallEnded` and get her `shutdown` acknowledged with
the post still parked. It failed 3/3 attempts on `cbbe3e6e` (no `CallEnded`
within 10 s) and passes with the candidate fix.

### Test runs

From the worktree root, default nextest profile (`retries = 4`):

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core \
  --test core_integration_test --features integration-testing \
  -E 'test(race_audit_call_video)' --no-fail-fast
```

| Run | Result |
|---|---|
| 1 | `TRY 5 FAIL [ 3.856s]` — 5/5 |
| 2 | `TRY 5 FAIL [ 3.851s]` — 5/5 |
| 3 | `TRY 5 FAIL [ 3.890s]` — 5/5 |
| 4 (20 `yes` burners on 20 cores) | `TRY 5 FAIL [ 4.021s]` — 5/5 |
| with the candidate fix (`--retries 0`) | `1 passed` in 1.1 s |

The precondition (Alice's collector inside `post`, then
`call_controller_result` on Alice after Bob's hang-up) converged on every
attempt; the failure is the bounded 3 s poll for `CallEnded`, with the slot
still `ActiveDirect`. The `ReleaseOnDrop` guard frees the park on unwind so the
shutdown guard can still finish both clients after a failed assertion.

## Investigated and ruled out

* **`CallSlot::wait_for_release` wakeup loss** — pin → `enable()` → re-snapshot →
  await with `notify_waiters` is the correct pattern; every releaser notifies
  after dropping the lock; the generation check covers release-then-reacquire.
* **`end_call` landing on a newer call for the same peer** — `request_end_call`
  stores the snapshotted generation and `end_call_requested` discards a permit whose
  generation no longer owns the slot; no interleaving found where the hang-up
  reaches the next call.
* **`CallPorts::open_port` TOCTOU** — snapshot → `directories.session(peer).await`
  → `call_port(owner)`: the port registration is re-validated against the exact
  owner, `is_open` and `stop_session`; `close_call_port` runs synchronously after
  the controller exits and before the slot is released, so a port can never be
  reached by a later call.
* **Chat queue (8) saturating while the call ends** — `close_call_port` and
  `chat_queue.close()` are back-to-back with no await; a `send_chat` waiting for
  capacity fails with `NoActiveCall` through the biased `closed()` arm.
* **`CallEnded` reason fidelity** — remote `Goodbye`, stream error, controller
  error and session stop each map to a distinct `CallEndMessage`; the only
  overwrite is `audio.stop()` failing (requires the collector task to panic, which
  `JoinError` surfaces only on a panic) — not reachable without an injected panic.
* **Video sessions table** (`VideoSessions::stop`/`stop_all`/`install`/`worker_joined`):
  claim-under-lock, exactly one Terminal per session, `Stopping` keeps the place
  until the join, a stale launch cannot adopt a reused id — all hold by reading;
  no reachable interleaving found. Known-open items `video_transport-1..4` from
  the 2026-12-01 hunt are unchanged and not re-reported.
* **Video through the public API on Linux** — `request_video_source` is always
  `Unavailable` (`capture_input` has no Linux device) and `stop_video_source` for an
  unknown id is `NotFound`, so coordinator-level interleavings (Stop awaiting the
  worker join inside the controller loop, Terminal ordering against `CallEnded`)
  cannot be driven from the integration crate; `internal::video` is `pub(crate)`.

## Resolution: call-video-1

Fixed by phase 1 of the [fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md#phase-1-no-resource-owner-awaits-the-frontend): every frontend observation goes through one dispatcher owned by the handle (`FrontendEvents`, `internal/frontend_events.rs`), which invokes callbacks in emission order and never makes the emitting task wait for the answer. `shutdown()` flushes the invocations last and never waits for the frontend. See [frontend-callbacks-pin-resource-owners](../../solutions/runtime-errors/frontend-callbacks-pin-resource-owners-2026-12-18.md). Statistics are a level: the collector publishes each sample to a `watch` slot read by one detached forwarder, so a parked `post` skips stale samples and never holds the collector that `CallAudio::stop` joins.

Regression tests: `race_audit_call_video_parked_statistics_post_pins_call_teardown` and the system test `test_race_audit_call_teardown_not_pinned_by_parked_statistics_post` (both pass unchanged), plus `frontend_events_parked_frontend_holds_no_call_room_or_shutdown`.
