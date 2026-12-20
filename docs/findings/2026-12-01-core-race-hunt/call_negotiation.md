---
title: Core race hunt — call_negotiation findings
date: 2026-12-01
module: telepathy-core
tags: [race-condition, call-slot, end_call, notify, accept-prompt, call-controller]
problem_type: race-condition
---

# Core race hunt: call negotiation

Scope: `perform_call_handshake_dispatch`, `acquire_incoming_call_slot`,
`handle_outgoing_hello_response`, `negotiate_incoming_call`, `negotiate_outgoing_call`,
`call`/`call_controller`, `PendingDirectCallSlot`, the accept-prompt transfer
registries and `TelepathyHandle::start_call`/`end_call`. Tests live in
`rust/telepathy-core/tests/core_integration_test/call/negotiation_races.rs`.

| ID | status | location | mechanism | test | observed failure |
|---|---|---|---|---|---|
| call_negotiation-1 | **fixed** — hang-ups are tagged with the call-slot generation; stale permits are discarded | `rust/telepathy-core/src/internal.rs:428` (`end_call`), `core.rs:2872` (`call_controller`), `core.rs:2280` (`negotiate_outgoing_call`) | `SessionState::end_call` is a `Notify` whose permit outlives the call it was raised for; an `end_call` landing in the teardown window (controller gone, slot still `ActiveDirect`) latches a permit that ends the *next* call on the session silently | `race_call_negotiation_end_call_during_remote_hangup_teardown_ends_next_call_silently` | `timed out waiting for alice must reach Connected on the call after the double hang-up ...; states recorded since the baseline: []` |
| call_negotiation-2 | **fixed** — `end_call` on a ringing offer declines it; stale permits are discarded | `core.rs:1880` (`negotiate_incoming_call` accept select), `internal.rs:428` | Same latched permit, raised while an incoming offer is prompting: the select never polls `end_call`, the hang-up is ignored, and the permit tears down the call the user then accepts | `race_call_negotiation_end_call_during_accept_prompt_ends_accepted_call_silently` | `timed out waiting for bob must reach Connected after accepting ...; states recorded since the baseline: []` |
| call_negotiation-3 | **fixed** — a failed prompt task releases the pending slot and rejects before the error propagates | `core.rs:1976` (`accept_result?`), `core.rs:1466-1483` (`session_outer` error path) | An `Err(JoinError)` from the platform accept task returns from `negotiate_incoming_call` with the `PendingIncoming` slot still held and nothing parked; the error is not session-critical, so the session keeps running with a slot nobody owns | `race_call_negotiation_crashed_accept_prompt_leaks_pending_incoming_slot` | `a crashed accept prompt must not leave the PendingIncoming slot owned by nobody` (`left: PendingIncoming, right: Idle`) |
| call_negotiation-4 | **fixed** (mechanism confirmed by reading; post-install state reproduced) — a replaced session leaves the pending outgoing call to its replacement without a callback | `core.rs:2166` (`OutgoingSlotDecision::StaleSession`), `core.rs:899-933` (collision install) | A `start_call` permit notified to a session that is replaced before it polls is consumed by the stale session between map install and `teardown()`; it emits `CallEnded("already active")` while the replacement connects the call | `race_call_negotiation_stale_session_start_call_reports_spurious_already_active` | `CallEnded("A call is already active")` before `Connected` |
| call_negotiation-5 | **fixed** (found by the system test) — a session that ended its call with its own goodbye ignores the peer's first plain goodbye while redialing | `core.rs` `negotiate_outgoing_call` / `handle_outgoing_hello_response` (`Goodbye` arm), `call_controller` | In a double hang-up both controllers write a plain `Goodbye` and neither reads the other's. The caller redials before reading the peer's goodbye, so it lands in the new negotiation and ends it ("did not accept") while the peer auto-accepts the new `Hello` and connects alone | `race_call_negotiation_crossing_hang_up_goodbye_ends_next_call_on_one_side_only` | `alice: CallEnded("Bartholomew Okafor did not accept the call", true), bob: Connected` |

## call_negotiation-1: An `end_call` during the remote-hangup teardown window latches a permit that ends the next call silently

### Interleaving

1. Alice calls Bob; Bob accepts; both controllers run (`Connected` on both sides).
2. Bob hangs up. Alice's `call_controller` reads the `Goodbye`, breaks with
   `Notify { remote: true }` and returns. From here on **nothing polls
   `SessionState::end_call`** for this call.
3. `call()` tears down: `video.stop_all`, `stop_io.cancel()`, joins the audio
   tasks, then `statistics_handle.await`. Only after `call()` returns does
   `call_handshake` run `release_if_match(expected_active)`. For that whole
   span the call slot is still `ActiveDirect`.
4. Alice presses hang-up in that span (the double hang-up). `end_call`
   snapshots `ActiveDirect`, calls `session_state.end_call.notify_one()` — no
   waiter, so a **permit is stored** — and waits for the release.
5. Teardown finishes; the slot is released; `CallEnded` is delivered; `end_call`
   returns. The permit stays on the session, which outlives the call.
6. Alice calls Bob again on the same session. `negotiate_outgoing_call` sends
   `Hello` and its select finds `end_call.notified()` ready: goodbye, release,
   `CallEnded` outcome without any frontend notification. (If the `HelloAck`
   wins the race instead, `call_controller` delivers `Connected` through
   `deliver_callback_against_teardown`, which is biased to the stale permit, so it
   sends a goodbye and returns `Silent`.) Either way the caller sees neither
   `Connected` nor `CallEnded`; Bob is prompted, may connect, and is handed a
   goodbye.

### Evidence

```
thread 'race_call_negotiation::race_call_negotiation_end_call_during_remote_hangup_teardown_ends_next_call_silently'
panicked at telepathy-core/tests/core_integration_test/race_call_negotiation.rs:225:9:
timed out waiting for alice must reach Connected on the call after the double hang-up \
(a stale end_call permit from the previous call must not end it silently); \
states recorded since the baseline: []
```

Fails all 5 tries (`TRY 5 FAIL`, 10.8 s per try). Alice's trace for the second
call shows the permit being consumed before any `HelloAck` could arrive:

```
event="call_controller_result" remote=true            # first call: bob's goodbye, controller exits
... call_controller_returned                           # teardown parked on statistics_handle (slot still ActiveDirect)
... call_handshake_ended                                # park released; slot released; CallEnded
event="outgoing_negotiation_waiting_hello_ack"         # second call: Hello sent
event="end_call_notified_waiting_hello_ack"            # stale permit: goodbye, release, no CallEnded
# bob, same millisecond:
event="accept_prompt_interrupted_by_message" Goodbye { reason: None }
```

### Why it is a bug

The frontend's only signal that a call is over is `CallEnded`. After the user
hangs up on a call the peer already ended, the next call they place from that
contact never connects and never ends; the UI stays in its calling state. The
window is the whole audio/video/statistics join of the previous call, which is
easily tens of milliseconds and grows with slow device teardown.

### Fix direction

Bind the hang-up to a single call. Either drain the `end_call` permit when a
call starts — in `call_handshake` before `call()` and at the top of
`negotiate_outgoing_call`, the way `discard_stale_room_start_call` drains
`start_call` after a room handshake — or replace the `Notify` with a per-call
token (`CancellationToken` stored in the slot snapshot) that `end_call` cancels
against the generation it snapshotted.

### Resolution (2026-12-01)

**Fixed.** `TelepathyHandle::end_call` now records the call-slot generation it targets
(`SessionState::request_end_call`), and every direct-call consumer waits on
`SessionState::end_call_requested`, which drops permits whose generation no longer owns
the slot (`stale_end_call_discarded`). `SessionState::teardown` stops raising `end_call`
(teardown is `stop_session`). The regression test passes unchanged. See
[A Hang-Up Permit Must Not Outlive the Call It Was Raised For](../../solutions/runtime-errors/end-call-permit-outlives-its-call-2026-12-01.md).

## call_negotiation-2: `end_call` while an offer is ringing is ignored and then ends the call the user accepts

### Interleaving

1. Alice calls Bob; Bob's accept prompt is open (`PendingIncoming`).
2. Bob calls `end_call`. The slot owner is `PendingIncoming`, so no withdrawn
   offer is recorded and `session_state.end_call.notify_one()` stores a permit.
   The accept-prompt select in `negotiate_incoming_call` polls `stop_session`,
   the offer expiry, the prompt and incoming messages — never `end_call` — so
   the prompt stays open and `end_call` blocks until `END_CALL_SLOT_RELEASE_TIMEOUT`.
3. Bob accepts. `call_controller` races `Connected` against `end_call`, loses,
   sends a goodbye and returns `Silent`: no `Connected`, no `CallEnded` on Bob's
   side; Alice connects and immediately receives the goodbye.

### Evidence

```
thread 'race_call_negotiation::race_call_negotiation_end_call_during_accept_prompt_ends_accepted_call_silently'
panicked at telepathy-core/tests/core_integration_test/race_call_negotiation.rs:225:9:
timed out waiting for bob must reach Connected after accepting \
(the end_call he pressed while it rang must not silently end the accepted call); \
states recorded since the baseline: []
```

Fails all 5 tries (`TRY 5 FAIL`, 10.8 s per try). Both preconditions hold on every
try: `end_call` blocks on `wait_for_release` while the prompt is open, and the
prompt is still not cancelled afterwards (`accept_probe_b.cancelled == 0`).

### Why it is a bug

`end_call` is documented as "ends the current audio test, room, or call". A
ringing offer is a call (`end_call` takes the `PendingIncoming` owner), yet the
call is neither rejected nor ended, and the latched permit silently kills the
call the user accepts afterwards. The current Flutter UI only exposes
`endCall()` for outgoing `active || pending` contacts, so this is reached
through the API rather than today's buttons; the data-flow bug is identical to
call_negotiation-1.

### Fix direction

Same permit drain as call_negotiation-1 so the accepted call connects. In
addition, `end_call` against a `PendingIncoming` owner should resolve the prompt
as a rejection (cancel the prompt handle and let the `Ok(false)` branch send
`Reject` and release the slot) instead of returning without doing anything.

### Resolution (2026-12-01)

**Fixed.** The accept-prompt `select!` now polls `end_call_requested`: a hang-up on a ringing
offer declines it (pending generation released, prompt closed, `Reject` sent), so
`end_call` returns as soon as the slot is free and leaves no permit behind. The stale-permit
part is covered by the call_negotiation-1 fix.

**Test changed.** The original test asserted, as a precondition, that `end_call` during the
prompt does *not* close it and then accepted the same offer. That encoded the bug as the
contract (the doc above already called the ignored hang-up a bug). The test now requires
`end_call` to return within 3 s (its release timeout is 5 s) with Bob's slot idle, Bob's
prompt cancelled and Alice told the call ended, then places a second call on the same
session that both sides must connect. On the pre-fix code it fails at the first step.
See [the solution doc](../../solutions/runtime-errors/end-call-permit-outlives-its-call-2026-12-01.md).

## call_negotiation-3: A crashed accept prompt leaks the `PendingIncoming` slot

### Interleaving

1. Alice calls Bob; `acquire_incoming_call_slot` acquires `PendingIncoming`
   (`pending_slot = Some`), `get_accept_handle` hands back a `JoinHandle<bool>`.
2. The platform prompt task dies (here: it panics on its first poll, so the
   handle resolves to `Err(JoinError)`; in production the same shape comes from
   any panic on the Dart bridge side of the prompt).
3. `accept_result?` propagates the error out of `negotiate_incoming_call` while
   `pending_slot` is still `Some`. `PendingDirectCallSlot` has no `Drop`, and
   `AcceptPromptGuard::drop` only cancels the prompt handle; nothing releases the
   generation or parks it in `PendingAcceptTransferRegistry`.
4. `session_inner` returns `Err`; `session_outer`'s error path finds
   `snapshot.state == PendingIncoming`, which its `match` maps to `None` (it
   only handles `ActiveDirect` and critical `PendingOutgoing`). `ErrorKind::Join`
   is not session-critical, so the loop logs `session_error_recoverable` and
   continues on the same session.
5. The slot stays `PendingIncoming` for Alice with no owner. Bob's
   `join_room` and `start_call` fail with `CallAlreadyActive` until the session
   ends; Alice waits out her full `HELLO_TIMEOUT` because no `Reject` is sent.

### Evidence

```
thread 'race_call_negotiation::race_call_negotiation_crashed_accept_prompt_leaks_pending_incoming_slot'
panicked at telepathy-core/tests/core_integration_test/common.rs:1868:5:
assertion `left == right` failed: a crashed accept prompt must not leave the PendingIncoming slot owned by nobody
  left: PendingIncoming
 right: Idle
```

Fails all 5 tries (`TRY 1`..`TRY 5 FAIL`, ~0.9 s per try). The
`tokio-rt-worker` panic at `race_call_negotiation.rs:200` in every try is the
injected prompt-task panic itself.

### Why it is a bug

Every error path around the accept prompt (`stop_session`, offer expiry,
decline, goodbye, `setup_call` failure) releases or parks the pending generation;
the prompt handle itself failing is the one path that does not. A single
panicking platform task wedges all calls on that peer's session.

### Fix direction

Match on `accept_result` instead of `?`: in the `Err` arm drop the guard
(cancelling the prompt) and `release_pending` before returning the error — or
give `PendingDirectCallSlot` a `Drop` that releases when its session is absent,
mirroring `AcceptPromptGuard`. `session_outer`'s error path could also treat a
`PendingIncoming` slot for this peer as releasable when the session is current
and no transfer is parked.

### Resolution (2026-12-01)

**Fixed.** `negotiate_incoming_call` matches on the prompt result; on `Err(JoinError)` it
releases the pending generation, closes the prompt and sends a best-effort `Reject` before
returning the error (the session still logs `session_error_recoverable`). The regression test
passes unchanged. See
[A Crashed Accept Prompt Must Release Its Pending Call Slot](../../solutions/runtime-errors/crashed-accept-prompt-leaks-pending-slot-2026-12-01.md).

## call_negotiation-4 (suspected): stale `start_call` permit emits a spurious `CallEnded("already active")` while the replacement connects the call

`start_call_with_operation` notifies the session that is current under the read
lock. If that session is replaced before it polls `session_inner`, the
replacement re-arms the `PendingOutgoing` intent (`session_rearmed_pending_outgoing`)
and connects the call. The old session, if scheduled between
`states.insert(peer, new)` (map install, write lock dropped) and
`old_state.teardown()` (`stop_session.cancel()`), still sees the `start_call`
permit and runs `negotiate_outgoing_call` → `acquire_outgoing_call_slot` →
`OutgoingSlotDecision::StaleSession` → `CallEnded(CALL_END_ALREADY_ACTIVE, true)`.
The frontend would show "a call is already active" and then `Connected`.

The window contains no `.await` on the installer's side, so it only opens on a
multi-thread runtime when the old session's task is mid-poll on another
worker. I found no harness probe that widens it deterministically (the
install and the teardown are back-to-back in `open_session`), so this is
recorded as suspected. Fix direction: in the `StaleSession` branch do not emit
`CallEnded` when the slot is still `PendingOutgoing` for this peer (the
replacement owns it); or cancel the old session's `stop_session` before
publishing the replacement in the map.

### Resolution (2026-12-01)

**Fixed.** The mechanism holds on reading. Between `start_call`'s notify and the replaced
session's teardown, nothing stops it from consuming the permit, and the replacement
re-arms the same `PendingOutgoing` call. In the `StaleSession` branch, a session that sees a
replacement in the map while the slot is still `PendingOutgoing` for the peer now logs
`outgoing_call_left_to_replacement` and returns without a callback; every other stale case
keeps its `CallEnded`. The new test
`race_call_negotiation_stale_session_start_call_reports_spurious_already_active` reproduces the
post-install state deterministically: it swaps the map entry to `SessionState::new_for_test`,
holds the pending slot, hands the permit to the replaced session, then restores it as the
replacement and re-arms. On the pre-fix code it records
`CallEnded("A call is already active")` before `Connected`. See
[A Replaced Session Must Not Report the Call Its Replacement Connects](../../solutions/runtime-errors/stale-session-reports-replacement-call-ended-2026-12-01.md).

## call_negotiation-5: The peer's crossing hang-up goodbye ends the next outgoing call on one side only

Found by the system test `test_call_double_hang_up_then_next_call_connects`, which
failed once in ten full system-test passes on `codex/core-network-race-hunts`
(artifacts `/tmp/telepathy-system-tests-artifacts/ten-pass-8`).

### Interleaving

1. Alice and Bob are in a direct call. Both hang up at about the same time. Each
   `call_controller` takes its `end_call` branch and writes `Goodbye { reason: None }`,
   so the two goodbyes cross and neither controller reads the other's.
2. Alice's controller exits and her slot is released. She calls Bob again at once:
   `negotiate_outgoing_call` writes `Hello` and waits for `HelloAck`.
3. Bob's goodbye for the call that just ended arrives now. `handle_outgoing_hello_response`
   treats a plain goodbye as terminal: Alice gets `CallEnded("bob did not accept the call")`
   and releases the slot.
4. Bob's idle session reads Alice's goodbye (`session_message_unexpected`), then her new
   `Hello`, auto-accepts, sends `HelloAck` and starts `call_controller`: Bob is `Connected`.
5. Alice's idle session drops the `HelloAck` as `session_message_unexpected` and sends
   nothing, so Bob's controller stays in the call (only `call_controller_unexpected_message
   KeepAlive` every 10 s). Split brain: Bob is stuck on the call screen.

Only the caller is exposed. Bob's goodbye is written inside the previous call, while
Alice's new `Hello` is written after hers, so on Bob's stream Alice's goodbye always
comes first and his idle session discards it. On Alice's side nothing orders Bob's
goodbye against her redial.

### Evidence

System test (alice, then bob, relative seconds):

```
alice 29.029 outgoing_negotiation_waiting_hello_ack
alice        CallEnded('bob did not accept the call')
alice 29.087 session_message_received HelloAck -> session_message_unexpected HelloAck
bob   29.049 session_message_unexpected Goodbye -> Hello offer_id=3222671205714445254
bob          call_controller_starting
bob   +10 s, +20 s call_controller_unexpected_message KeepAlive
```

Deterministic reproduction: Bob's chat delivery is parked and Alice sends a chat, so
Bob's controller sits inside `message_received` and reads nothing. Bob's `end_call`
latches a hang-up for the live call; Alice hangs up and redials until her second
`outgoing_negotiation_waiting_hello_ack`; then Bob's controller is released, takes the
hang-up first (biased select) and writes its goodbye into Alice's negotiation. On the
pre-fix tree it fails 5/5 (`--stress-count 5 --retries 0`, ~0.85 s each):

```
panicked at telepathy-core/tests/core_integration_test/race_call_negotiation.rs:964:5:
the call placed after a double hang-up must connect on both sides; bob's goodbye for the
previous call must not end it (alice: CallEnded("Bartholomew Okafor did not accept the call", true), bob: Connected)
```

and its trace matches the system test: Bob's listener logs `session_message_unexpected
Goodbye` and `call_controller_starting`, Alice's dialer logs `session_message_unexpected
HelloAck`.

### Resolution (2026-12-01)

**Fixed** without a wire change. When a call controller ends the call with our own goodbye
(hang-up, stream error, or teardown during `Connected`) it records on the session that the
peer's goodbye for that call may cross it (`SessionState::expect_crossing_goodbye`). The
session's next read outside a call settles the record (`observe_peer_message`): a goodbye
consumes it, and anything else the peer can only send after that call (keep-alive,
`Hello`, `HelloAck`, `Reject`, `Busy`) clears it. Chat and video do not touch it. While
a direct outgoing negotiation waits for `HelloAck`, a plain goodbye that consumes the
record is logged as `stale_call_goodbye_ignored` and skipped. The regression test passes,
and the system scenario passed 10/10 twice with no reruns. The second run kept all
artifacts, and one iteration logged `stale_call_goodbye_ignored` and still connected.
See [The Peer's Crossing Hang-Up Goodbye Ends the Next Outgoing Call](../../solutions/runtime-errors/stale-call-goodbye-ends-next-outgoing-call-2026-12-01.md).

## Investigated and not reproduced

- Hypothesis 2 (hang-up recorded after the replacement checked
  `WithdrawnOffers`): `end_call` always notifies the session that is current
  under the read lock; if the replacement is already installed it receives the
  `end_call` directly in `negotiate_outgoing_call` (`end_call_notified_waiting_hello_ack`),
  and if it is not yet installed the `take` at `session_outer` start covers it.
  No ordering found where the goodbye is lost.
- Hypothesis 3 (parked prompt then replacement cancelled before adoption): the
  park reaper (`PARKED_ACCEPT_TRANSFER_TIMEOUT`) and `reset_sessions` →
  `cancel_all` both close the prompt; no leak path found beyond what
  `accept-prompt-expiry-collision-leaks` already fixed.
- Hypothesis 5 (stale snapshot in `acquire_incoming_call_slot`): the snapshot
  check and `try_acquire_incoming` happen under one read-lock hold with no
  `.await` between them, and the post-`SUPERSEDED_CALL_RELEASE_TIMEOUT` path
  re-validates. Not reproducible.
- Hypothesis 6 (new call refused after `stop_session` mid-call): the active
  slot is released only when `call()` finishes tearing down, after
  `stop_session` returns. A `start_call` issued in that span fails with
  `CallAlreadyActive`, but the new session's dial takes longer than the join, so
  the ordering is not forced without a teardown hook; the stale-permit finding
  above is the user-visible consequence of the same window.

## Test runs

All runs from `/home/coder/.codex/worktrees/core-network-race-hunts/telepathy/rust`:

```sh
CARGO_TARGET_DIR=/home/coder/.codex/worktrees/core-network-race-hunts/target-call_negotiation \
cargo nextest run -p telepathy_core --test core_integration_test --features integration-testing \
  -E 'test(race_call_negotiation)'
```

Default nextest profile (`retries = 4`, so `TRY 5 FAIL` means five consecutive
failures).

- 02:18 UTC, two tests: `TRY 1`..`TRY 5 FAIL` for both
  `race_call_negotiation_end_call_during_accept_prompt_ends_accepted_call_silently`
  (10.8 s per try) and
  `race_call_negotiation_end_call_during_remote_hangup_teardown_ends_next_call_silently`
  (10.9 s per try); `Summary: 2 tests run: 0 passed, 2 failed`.
- 02:24 UTC, three tests (fail-fast): the new
  `race_call_negotiation_crashed_accept_prompt_leaks_pending_incoming_slot`
  `TRY 1`..`TRY 5 FAIL` (~0.9 s per try); the other two logged `TRY 1 FAIL` with
  the same assertion text and were then cancelled by nextest's fail-fast.

Every failure above is the documented assertion; no try failed on a
precondition or on a harness error.
