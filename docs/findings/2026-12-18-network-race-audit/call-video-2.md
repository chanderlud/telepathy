---
title: Network race audit — call-video findings, second wave
date: 2026-12-18
module: telepathy-core
tags: [race-condition, call-controller, chat, frontend-callback, teardown]
problem_type: race-condition
---

# Network race audit: call-video, second wave

Scope: `rust/telepathy-core/src/internal/call/` (`slot.rs`, `port.rs`, `chat.rs`,
`controller/mod.rs`) and `rust/telepathy-core/src/internal/video/` (`mod.rs`,
`call/mod.rs`, `transport/mod.rs`, `platform/mod.rs`), read again on
`codex/network-race-audit` @ `30bf034a` (master @ `cbbe3e6e` plus the first wave's
tests). The first wave's results are in [call-video.md](call-video.md) and are not
repeated here. Tests live in
`rust/telepathy-core/tests/core_integration_test/race_audit_call-video-2.rs`.

| ID | Status | Where | Mechanism | Test |
|---|---|---|---|---|
| call-video-2-1 | Confirmed (two surfaces) | `call/controller/mod.rs` `call_controller`, the `ProtocolMessage::Chat` arm | the controller awaits `message_received` inline in its `select!` loop, so while the frontend answers one chat delivery the loop reads no `Goodbye`, `end_call` or `stop_session`: the slot stays `ActiveDirect`, no `CallEnded`, `end_call` returns after its 5 s bound with the call still held, and `shutdown()` pins on the session worker | `race_audit_call_video_parked_message_received_pins_call_controller`; `race_audit_call_video_parked_message_received_pins_end_call` |

## call-video-2-1: a parked `message_received` pins the call controller

**Status: Confirmed.**

### Where

`DirectCalls::call_controller` (`call/controller/mod.rs`) runs one `select!` loop
over `stream_errors`, `end_call_requested`, `stop_session`, video actions,
`read_message` and the call's chat queue. The `read_message` arm handles
`ProtocolMessage::Chat` by awaiting the frontend callback inline:

```rust
ProtocolMessage::Chat { text, attachments } => {
    self.callbacks.message_received(ChatMessage { .. }).await;
}
```

Nothing races that await against the two teardown signals the loop otherwise
honours. `Connected` is protected by `deliver_callback_against_teardown_with`, and
`CallEnded` is delivered only after the slot is released (`call_handshake`), but a
chat observation sits inside the loop's critical section.

### Mechanism

While the callback is parked the controller task is inside the `read_message`
arm's body, so no other arm is polled:

* the peer's `Goodbye` stays unread behind the chat frame; the loop never reaches
  the `Notify { remote: true }` outcome, so `run_direct_call` does not close the
  port, `call_handshake` does not run `release_if_match`, and no `CallEnded` is
  emitted — the frontend stays on the call screen for a call whose peer left;
* a local `end_call` stores a permit (`request_end_call`) that
  `end_call_requested` never consumes. `TelepathyHandle::end_call` waits on
  `wait_for_release` for `END_CALL_SLOT_RELEASE_TIMEOUT` (5 s) and returns with
  the slot still `ActiveDirect`, so the user leaves the call screen and every
  later `start_call`, `join_room` or `audio_test` fails with `CallAlreadyActive`;
* `stop_session` (session teardown, manager restart, `shutdown`) is not
  observed either. The directory drain cancels it, calls
  `SessionState::teardown` → `video.stop_all`, and then joins the session worker,
  which is this same task: `shutdown()` and `restart_manager()` never return. This
  is the class `state_lifecycle-1` fixed for `manager_state(Stopped)`, on a fourth
  path. The first wave recorded `session-3` (`call_handshake`'s terminal
  `CallEnded`) and `call-video-1` (the statistics `post` join); neither fix
  touches the chat arm, so a parked chat keeps the call pinned after both are
  fixed.

Only chat arrives on this path: `Video` envelopes are answered synchronously by
`CallVideo::receive`, and the port's video commands are settled with
`settle_closed`.

### Trigger

1. Alice and Bob are `Connected`.
2. Alice's frontend stops answering `message_received` (engine tearing down,
   isolate paused, or a handler that blocks on disk I/O for an attachment).
3. Bob sends one chat line. Alice's controller reads it and parks inside
   `message_received`.
4. Bob hangs up, or Alice's user does, or the app is shut down.

### Symptom

After the peer hangs up the user never leaves the call screen. A local hang-up
returns after five seconds with the call still active; the next call to anyone
fails with "a call is already active" until the app is restarted. During app
shutdown, `shutdown()` never returns.

### Reproduction

Both tests park Alice's `message_received` through a `MockCoreCallbacks`
expectation (the common harness has no control point for chat), wait until the
park reports the controller inside the callback, and then act.

`race_audit_call_video_parked_message_received_pins_call_controller`: Bob hangs
up (`end_call` returns once his slot is released, so his `Goodbye` is on the
wire); Alice must observe `CallEnded` and an idle slot within 3 s. Fails on

```
call-video-2-1: alice must observe CallEnded after bob hung up even while her frontend
stops answering message_received; observed [Connected], slot Ok(ActiveDirect)
```

`race_audit_call_video_parked_message_received_pins_end_call`: Alice hangs up
herself; `end_call` is awaited (bounded at 20 s) and the slot must then be idle
within 3 s. On the current code `end_call` returns after its 5 s bound with the
slot still held, so it fails on

```
call-video-2-1: alice's call slot must be released after the hang-up; slot ActiveDirect
```

Attempts failed: 20/20 per test over four runs (nextest default profile,
`retries = 4`, `TRY 5 FAIL` every time); see the run table below. The second
test takes ~9 s per attempt because `end_call` first exhausts its 5 s bound.

### Fix direction

Keep the loop responsive while chat is delivered: hand each `Chat` message to a
per-call forwarder task that awaits `message_received` in order and that no
teardown joins — the shape `session_video` already uses for `video_lifecycle` —
and drop its sender when the controller exits so a parked delivery cannot
outlive the call by more than the frontend's own delay. Alternatively race the
callback against `end_call_requested` and `stop_session` and requeue the message
when a signal wins, at the cost of losing it if the call ends first. Either way,
the loop's `Goodbye`, `end_call` and `stop_session` arms must stay polled.

**Validated against a candidate fix:** replacing the inline await with an
unbounded per-call channel drained by a `spawn_task` forwarder
(`while let Some(message) = chat_events.recv().await { callbacks.message_received(message).await }`)
turns both tests green; reverted with
`git checkout -- rust/telepathy-core/src/internal/call/controller/mod.rs`.

End to end: `system-tests/tests/test_race_audit_scenarios.py::test_race_audit_call_controller_not_pinned_by_parked_chat_delivery` runs `race_audit_call_controller_not_pinned_by_parked_chat_delivery.yaml`: two CLIs in network namespaces, with Alice parking her chat callback through the `message_received` stall this audit added to `telepathy-cli`. Bob sends a chat message and hangs up; Alice must then observe `CallEnded` and get her `shutdown` acknowledged with the delivery still parked. It failed 3/3 attempts on the audited code (no `CallEnded` within 10 s) and passes with the candidate fix.

### Test runs

From the worktree root, default nextest profile (`retries = 4`):

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core \
  --test core_integration_test --features integration-testing \
  -E 'test(race_audit_call_video_2)' --no-fail-fast
```

| Run | Result |
|---|---|
| 1 | `pins_call_controller` `TRY 5 FAIL [ 3.795s]`, `pins_end_call` `TRY 5 FAIL [ 8.886s]` — 5/5 each |
| 2 | `TRY 5 FAIL [ 3.792s]`, `TRY 5 FAIL [ 8.841s]` — 5/5 each |
| 3 | `TRY 5 FAIL [ 3.842s]`, `TRY 5 FAIL [ 8.843s]` — 5/5 each |
| 4 (after the revert) | `TRY 5 FAIL [ 3.839s]`, `TRY 5 FAIL [ 8.846s]` — 5/5 each |
| with the candidate fix (`--retries 0`) | `2 passed` in 0.9 s |

The precondition (Alice's controller inside `message_received`, then Bob's
`end_call` returning) converged on every attempt; the failure is the bounded poll
for `CallEnded` / an idle slot with the slot still `ActiveDirect`. The
`ParkedChatCall` drop releases the park before shutting both clients down, so a
failed assertion still lets the harness finish.

## Investigated and ruled out

* **`CallSlot` transitions and generations** — every idle→non-idle acquisition
  bumps the generation under the lock; `release`, `release_if_match` and
  `release_if_pending_for_peer` notify after dropping the lock;
  `wait_for_release` pins, enables and re-snapshots before awaiting.
  `activate_direct_call` runs as the first statement of `call_handshake`,
  synchronously after `perform_call_handshake_dispatch` takes the pending slot, so
  no release-and-reacquire can slip between the pending owner and the activation.
* **`end_call_requested` permit handling across `select!` iterations** — the
  future is recreated on every loop iteration; a `notify_one` that lands while no
  `Notified` future is alive stores a permit the next iteration consumes, and a
  waiter woken inside a dropped `select!` branch hands its notification on, so no
  hang-up is lost while the loop is in another arm. A permit from an earlier
  generation is discarded against the live snapshot.
* **`release_if_pending_for_peer` ignoring the generation** — its only caller
  (`release_pending_if_current`) runs from `call_handshake`'s failed activation,
  where the pending owner cannot have changed between `take()` and
  `activate_direct_call`; not reachable.
* **`CallPorts` across two calls for one peer** — `close_call_port(G1)` and
  `release_if_match(G1)` are ordered before `CallEnded`; `open_call_port(G2)`
  registers under the new generation and `call_port(owner)` re-validates owner,
  `is_open` and `stop_session`. A send waiting for chat capacity fails with
  `NoActiveCall` through the biased `closed()` arm; video start/stop settle as
  `NoSession`/`NotFound` when the port closes.
* **`send_chat` taking attachment data before the send** — the caller's
  `ChatMessage` loses its bytes even when the send fails with `NoActiveCall`, but
  the handle only receives a copy across the bridge, so nothing user-visible
  depends on it.
* **Audio test versus an incoming call** — `audio_test` acquires `AudioTest` only
  from idle; an incoming `Hello` while it runs gets `Busy`, and a start during a
  pending prompt gets `CallAlreadyActive`. The test's only skip of
  `release()` needs `CallAudio::stop` to fail, which requires a panic in the
  statistics collector (as the first wave noted).
* **`stream_errors` not raced against the `Connected` delivery** — an audio
  error that lands while `Connected` is parked is handled as soon as the callback
  completes, and `end_call` still wins the race; no stuck state.
* **`VideoSessions` table** — re-read `admission`, `claim`, `install`,
  `complete_startup`, `worker_joined`, `stop_where` and `stop_all` against
  concurrent stop/teardown/expire/Ready: exactly one Terminal per session, a
  `Starting` session stopped before `install` publishes Terminal and makes
  `install` drop the worker unpolled, `Stopping` holds the place until the join,
  `Ended` is suppressed for a locally cancelled worker and sent for a spontaneous
  exit or deadline. No new interleaving found; `video_transport-1` to `-4`
  remain open as recorded on 2026-12-01 and are not re-reported.
* **`CallVideo` `select!` arms dropped mid-poll** — `commands.recv`,
  `ended_receiver.recv`, `accept_uni`, the admission `prepare` borrow and
  `next_identified` all tolerate being dropped without losing a command, a
  stream or the preparation future.

## Resolution: call-video-2-1

Fixed by phase 1 of the [fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md#phase-1-no-resource-owner-awaits-the-frontend): every frontend observation goes through one dispatcher owned by the handle (`FrontendEvents`, `internal/frontend_events.rs`), which invokes callbacks in emission order and never makes the emitting task wait for the answer. `shutdown()` flushes the invocations last and never waits for the frontend. See [frontend-callbacks-pin-resource-owners](../../solutions/runtime-errors/frontend-callbacks-pin-resource-owners-2026-12-18.md). Chat is emitted without waiting and counted against a per-call backlog (100 unanswered messages or four maximum-size frames). Past either bound the call ends like a hang-up with `ErrorKind::FrontendUnresponsive`, the peer gets `GoodbyeReason::FrontendUnresponsive`, and both sides get a `CallEnded` that says so.

Regression tests: `race_audit_call_video_parked_message_received_pins_call_controller`, `race_audit_call_video_parked_message_received_pins_end_call` and the system test `test_race_audit_call_controller_not_pinned_by_parked_chat_delivery` (all pass unchanged), plus `frontend_events_chat_flood_ends_call_as_frontend_unresponsive`.
