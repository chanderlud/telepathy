---
title: Network race audit — session findings
date: 2026-12-18
module: telepathy-core
tags: [race-hunt, session, deferred-candidate, accept-prompt, hello-timeout, shutdown, callbacks]
problem_type: race-condition
---

# Network race audit: session

Scope: `rust/telepathy-core/src/internal/session/` (`mod.rs`, `bootstrap.rs`,
`connect.rs`, `idle.rs`, `negotiation/{mod,incoming,outgoing}.rs`,
`room_handshake.rs`) on `master` @ cbbe3e6e, after the actor refactor (PRs #134 to
#136). Reproductions live in
`rust/telepathy-core/tests/core_integration_test/call/offer_protocol.rs` (session-1, session-2) and
`frontend/parked_callbacks.rs` (session-3); every
test FAILS on the code it was written against.

```sh
cd rust
cargo nextest run -p telepathy_core --test core_integration_test --features integration-testing \
  -E 'test(race_audit_)'
```

## Summary

| ID | Status | Where | Mechanism | Test | Observed failure |
|---|---|---|---|---|---|
| session-1 | **Confirmed** | `session/bootstrap.rs` deferred-candidate loop (`can_reply_busy`, `session_candidate_message_buffered`, promotion) | A `Hello` that reaches a parked collision candidate while the predecessor is idle is buffered for as long as the predecessor lives; on promotion it is negotiated as fresh, so the user is prompted for an offer whose caller gave up (`hello_ack_timeout`) long before | `race_audit_session_promoted_candidate_prompts_for_offer_abandoned_while_parked` | `session-1: a promoted deferred candidate raised an accept prompt for an offer whose caller deadline (HELLO_TIMEOUT = 10 s) elapsed while the candidate was parked; … observed 1 prompt(s)` — 19/19 observed |
| session-2 | **Confirmed** | `session/negotiation/incoming.rs` accept-prompt `sleep(HELLO_TIMEOUT)` arm; `session/negotiation/outgoing.rs` ringtone-extended `hello_timeout` | Prompt expiry is silent (no `Reject`/`Busy`) and the callee's window is a plain 10 s while a caller that sent a ringtone waits 20 s, so the caller keeps ringing for ten seconds after the callee's prompt closed | `race_audit_session_caller_keeps_ringing_after_callee_prompt_expired` | `session-2: the caller was still ringing 14.0s after start_call although the callee's prompt had expired at 10.0s …` — 22/22 at the assertion (one earlier try hit a harness precondition, since fixed; see Reproduction) |
| session-3 | **Confirmed** | `call/controller/mod.rs` `call_handshake` terminal `call_state(CallEnded).await` (inline in the session worker); `session/bootstrap.rs` `emit_inactive`/`pending_call_ended`; `runtime/manager/iteration.rs` `drain` joins every worker | Session workers deliver frontend callbacks inline and the manager drain joins them, so a frontend that stops answering `call_state` (or `session_status`) pins `shutdown()` forever | `race_audit_session_shutdown_waits_for_parked_call_ended_callback` | `session-3: shutdown() waited on the parked CallEnded callback instead of completing …; it did complete after the callback was released: Some(true)` — 20/20 |

## session-1: A promoted deferred candidate prompts for an offer the caller abandoned while it was parked

**Status: Confirmed.**

### Where

`rust/telepathy-core/src/internal/session/bootstrap.rs`, `initialize_session`, the
`Admission::Deferred` loop (lines 182–263):

- `can_reply_busy` (199–219) is true only when the call slot is `ActiveDirect` for
  this peer on the predecessor. In every other slot state a valid `Hello` falls to
  the `_ =>` arm (233–242) and becomes `transport.buffered_message`.
- The loop then waits for `candidate.cancelled()`, `connection.closed()` or
  `old_state.finished()` (248–255) with no bound tied to the offer, promotes and
  hands the transport, buffered message included, to `session_outer` (264, 304–313).
- `session/idle.rs` `session_inner` reads the buffered message first
  (`read_session_message`, 366–375) and runs `negotiate_incoming_call` on it.

### Mechanism

The deferred candidate keeps exactly one peer message, and the design delivers it
after promotion "as if it had just arrived". For a `Hello` that is wrong: the
offer carries an implicit deadline (`HELLO_TIMEOUT`, 10 s) on the caller, and a
caller whose `HelloAck` wait elapsed reports `hello_ack_timeout`, emits
`CallEnded("… did not respond")` and writes nothing more
(`negotiation/outgoing.rs` 403–428). The candidate never looks at the offer's age,
so the promoted session negotiates an offer that no longer exists.

### Trigger

1. A (lower key) and B have an idle session; B's connection is the predecessor on
   A's side.
2. B's path dies without A noticing yet (network change, NAT rebinding; QUIC idle
   timeout pending) and B reconnects. B's dial loses the tiebreaker, so A parks
   the new connection as a deferred candidate behind the predecessor.
3. B's user calls A on the new session. A's slot is `Idle`, so
   `can_reply_busy` is false and the `Hello` is buffered
   (`session_candidate_message_buffered`). B waits ten seconds, then
   `hello_ack_timeout` and gives up.
4. The predecessor finishes (idle timeout, keepalive write failure). The
   candidate promotes (`session_collision_candidate_promoted`) and the idle
   loop reads the buffered `Hello` → `negotiate_incoming_call` → the accept
   prompt opens for an offer B abandoned arbitrarily long ago.

### Symptom

The callee's phone rings for a call the caller placed (and gave up on) tens of
seconds earlier. Accepting sends a `HelloAck` that the caller's idle session
discards as `session_message_unexpected`, so the callee is placed in a
one-sided `Connected` call with silence until they hang up. Declining sends a
`Reject` into nothing.

### Reproduction

`race_audit_session_promoted_candidate_prompts_for_offer_abandoned_while_parked`
(scripted peer as B: predecessor session, parked candidate, `Hello` on the
candidate, 11 s of silence, then the predecessor closes). Assertion:

```
assertion `left == right` failed: session-1: a promoted deferred candidate raised an accept prompt for an offer whose caller deadline (HELLO_TIMEOUT = 10 s) elapsed while the candidate was parked; expected the stale buffered offer to be discarded, observed 1 prompt(s) (accepting it opens a one-sided call); call states recorded: []
  left: 1
 right: 0
```

19/19 observed attempts failed at this assertion (~12.4 s per try): 5/5 in each
of three complete runs (one with every core busy) plus the four tries visible
from the first run. The preconditions (`deferred_candidate`,
`candidate_keepalive_received`, `candidate_message_buffered`, zero prompts while
parked) held in every try.

### Fix direction

Timestamp the buffered message and, after `old_state.finished()` resolves and
the candidate is promoted, discard (or answer `Reject`) a buffered `Hello` whose
age has reached `HELLO_TIMEOUT`, logging `session_candidate_stale_hello_discarded`.
Equivalently, bound the wait after a `Hello` is buffered by the offer's remaining
deadline. Non-offer messages keep today's behaviour.

### Validated against a candidate fix

Validated against a candidate fix: `bootstrap.rs` records `Instant::now()` when
a message is buffered and clears `transport.buffered_message` after the final
wait when it is a `Hello` at least `HELLO_TIMEOUT` old; the test passes on its
first attempt (nextest stops at the first pass).
Reverted with `git checkout -- rust/telepathy-core/src/internal/session/bootstrap.rs`.

## session-2: The caller keeps ringing after the callee's accept prompt expired

**Status: Confirmed.**

### Where

- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` 267–284:
  the accept prompt's `sleep(HELLO_TIMEOUT)` arm cancels the prompt and
  releases the pending slot but writes nothing to the caller.
- `rust/telepathy-core/src/internal/session/negotiation/outgoing.rs` 326–331 and
  345: a caller that sends a custom ringtone waits `HELLO_TIMEOUT + 10 s`.

### Mechanism

The callee's prompt deadline is a fixed 10 s from the moment the prompt opens,
while the caller's deadline is 10 s from the `Hello` write plus 10 s when a
ringtone was sent "so the callee's device has time to download and play it
before deciding". The callee never gets that extra time, and when its prompt
expires it tells the caller nothing, so the two sides disagree for ten seconds.
The same silent expiry also applies when a prompt is transferred to a
replacement session (the 10 s sleep restarts), which lets a prompt outlive its
caller in the other direction.

### Trigger

1. A has `send_custom_ringtone` enabled and calls B; the `Hello` carries the
   ringtone, so A's `hello_deadline` is 20 s.
2. B's prompt opens at ~0 s and B does not answer.
3. At 10 s B's `sleep(HELLO_TIMEOUT)` fires: `accept_prompt_offer_expired`, the
   prompt is cancelled, the slot is released, nothing is sent.
4. A stays in its calling screen until 20 s, then `hello_ack_timeout` and
   `CallEnded("… did not respond", remote = true)`.

### Symptom

The callee's incoming-call prompt disappears after ten seconds while the caller
keeps ringing for another ten with no indication the call is dead.

### Reproduction

`race_audit_session_caller_keeps_ringing_after_callee_prompt_expired` (A sends a
ringtone from a transient `ringtone.sea`; B's prompt is never answered). After
B's prompt cancel, the `accept_prompt_offer_expired` log line and B's slot back
to `Idle`, the test waits four seconds for a `CallEnded` on A:

```
session-2: the caller was still ringing 14.04s after `start_call` although the callee's prompt had expired at 10.00s (opened at 2.0ms); expected the caller to learn the offer is dead within a few seconds of the callee's prompt expiring, observed no CallEnded (it arrives only at the ringtone-extended HELLO_TIMEOUT of 20 s); caller states: []
```

22/22 attempts failed at this assertion (~14.9 s per try; 5/5 in each of four
complete runs, two with every core busy). One try in the first loaded run,
before the test's precondition fix, failed one step earlier, at the test's own
`PendingIncoming == Idle` precondition:
the prompt is cancelled before `release_pending` completes, so the test now
waits for the release (`wait_for_slot_idle`) instead of sampling it. That try
was a harness race, not evidence, and the corrected test was re-run under load
(5/5 at the assertion).

The caller loads its ringtone from `ringtone.sea` in the process working
directory (the only public path to the extended deadline), so the test writes a
transient 1 KiB file there (nextest runs each test in its own process with the
package root as working directory) and removes it as soon as the callee's
prompt is open, long before any assertion. No other test reads the file
(`send_custom_ringtone` defaults to off).

### Fix direction

Tell the caller when the callee's prompt expires: write `Reject` (or a dedicated
"no answer" goodbye) in the `sleep(HELLO_TIMEOUT)` arm before releasing the
slot. Give the callee the ringtone extension as well, either by extending the
prompt when the `Hello` carried a ringtone or by carrying the caller's deadline
in the `Hello`, so a slow answer is not cut off ten seconds early. The prompt
transfer path should keep the original deadline instead of restarting it.

### Validated against a candidate fix

Validated against a candidate fix: the expiry arm in `incoming.rs` writes
`ProtocolMessage::Reject` before `release_pending`; the test passes on its
first attempt (nextest stops at the first pass).
Reverted with `git checkout -- rust/telepathy-core/src/internal/session/negotiation/incoming.rs`.

## session-3: `shutdown()` is pinned by a frontend callback a session worker awaits inline

**Status: Confirmed.** (The awaited call sits in `call/controller/mod.rs`, just
outside this scope, but the structure that makes it a shutdown bug is the
session worker's: `session_outer` runs the handshake inline and the worker is a
resource owner the manager joins.)

### Where

- `rust/telepathy-core/src/internal/call/controller/mod.rs` 163–166:
  `call_handshake` awaits `self.callbacks.call_state(CallEnded(..))` inline after
  the slot release.
- `rust/telepathy-core/src/internal/session/idle.rs` 194–199 and
  `session/bootstrap.rs` 371–380: `CallEnded` on the session-error paths;
  `session/bootstrap.rs` 397–420 (`emit_inactive`): `session_status(Inactive)`.
- `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` 296–306:
  `drain` cancels every session, then `while let Some(join) = self.workers.next().await`
  joins the session workers before `directory.close()` and `endpoint.close()`.
- `rust/telepathy-core/src/internal.rs` 403–411: `shutdown()` waits for the
  manager exit (`manager.join()`), which runs `drain`.

### Mechanism

The previous hunt fixed manager-state callbacks (state_lifecycle-1): `Stopped`
and `Failed` are delivered through `ManagerStates` so teardown never waits on
the frontend, and the actor plan says "Do not make shutdown wait for a frontend
to answer the final manager callback" and "Track observer tasks separately from
resource-owning tasks." The session worker still delivers `call_state` and
`session_status` inline, and `drain` joins it as a resource owner. Any of those
callbacks left unanswered holds the worker, and with it the directory close, the
endpoint close and `shutdown()` itself.

### Trigger

1. A and B are in a call. B hangs up; A's controller exits, the slot is released
   and `call_handshake` calls `call_state(CallEnded)`.
2. A's frontend does not answer that callback (engine tearing down, isolate
   paused, UI thread blocked) — exactly when `shutdown()` tends to be called.
3. `shutdown()` cancels the manager; `drain` tears the session down and joins
   A's session worker, which is parked in the callback. `shutdown()` never
   returns, the endpoint stays open and the Dart `shutdown` future never resolves.

### Symptom

`shutdown()` hangs. `lib/` awaits it when the engine stops, so the backend never
finishes tearing down, the QUIC endpoint stays reachable and a restart on the
same handle cannot proceed.

### Reproduction

`race_audit_session_shutdown_waits_for_parked_call_ended_callback`
(`CallEndedPark` on A; B hangs up; A's slot is `Idle` while the callback is
parked; `shutdown()` is bounded to 5 s, then the park is released):

```
session-3: shutdown() waited on the parked CallEnded callback instead of completing (the manager drain joins session workers, and the worker delivers call_state inline); shutdown must not depend on the frontend answering; it did complete after the callback was released: Some(true)
```

20/20 attempts failed at this assertion (~5.8 s per try; 5/5 in each of four
runs, one with every core busy). The trailing `Some(true)` in every try shows
the hang is the parked callback and nothing else: the same shutdown future
completed within the cleanup bound once the callback was released.

End to end:
`system-tests/tests/test_teardown_scenarios.py::test_race_audit_shutdown_acked_while_call_ended_callback_is_parked`
runs `shutdown_acked_while_call_ended_callback_is_parked.yaml`: two
CLIs in network namespaces, with Alice parking the terminal `CallEnded` through
the `call_ended` stall this audit added to `telepathy-cli`. Bob hangs up,
Alice's `callback_stalled` event confirms the delivery is parked, and the
`shutdown` sent then must be acknowledged. It failed 3/3 attempts on
`cbbe3e6e` (`send command timed out for actor 'alice' after 15.0s`) and passes
with the candidate fix below.

### Fix direction

Deliver session-worker callbacks the way manager states are delivered: spawn
the terminal `CallEnded` (and `Inactive`) onto a tracked observer task after the
resources are released, so the worker can finish and the drain can join it.
Keep the ordering rule from `terminal-call-state-before-slot-release` (the
spawn happens after `release_if_match`). Alternatively let `drain` abandon
callback delivery once `stop_manager` is cancelled. Note that
`emit_inactive` and the session-error `CallEnded` paths need the same treatment.

### Validated against a candidate fix

Validated against a candidate fix: `call_handshake` delivers the terminal
`CallEnded` through `spawn_task` after the slot release instead of awaiting it
inline; the test passes on its first attempt (nextest stops at the first pass).
That run also caught a flaw in the test's own cleanup (polling the completed
shutdown future a second time), fixed before the final run. Reverted with
`git checkout -- rust/telepathy-core/src/internal/call/controller/mod.rs`.

## Investigated and ruled out

- **`KeepAlive` interrupting the accept prompt.** `negotiate_incoming_call`'s
  `read_session_message` arm treats any frame as an interruption, but a
  well-behaved caller never ticks its keepalive while waiting for `HelloAck`
  (the interval is polled only by `session_inner`), and stream order puts every
  earlier keepalive before the `Hello`. Not reachable without a misbehaving peer.
- **Unbiased `session_inner` select with a buffered message and a re-armed
  `start_call` permit.** Either order is handled: a `Hello` consumed by
  `negotiate_outgoing_call` takes the simultaneous-dial path, and a `Hello` read
  first prompts with the permit latched for the next turn. No lost message.
- **`acquire_incoming_call_slot` when the predecessor holds `ActiveDirect` for
  the peer.** `SUPERSEDED_CALL_RELEASE_TIMEOUT` then a re-reserve; a failed
  `Busy` write propagates a transport error and leaves the slot with its owner.
  Sound.
- **`send_session_stopped_goodbye` finish/`stopped()` wait.** Bounded by
  `REPLACEMENT_GOODBYE_DELIVERY_TIMEOUT` (1 s).
- **`hello_ack_held_for_winning_dial` on the callee.** The prompt is disarmed and
  the answer recorded before the hold, so a replacement re-driving the offer
  applies the answer; after the 5 s wait a `HelloAck` is written only while the
  session is current. Residual edge: a dial that lands after the 5 s wait starts
  the call and ends it with `SessionReplaced`; needs a >5 s dial, left alone.
- **Room `Goodbye` grace in `negotiate_outgoing_call`.** The grace arm sleeps to
  an absolute deadline and `end_call_requested`/`stop_session` stay armed while
  it runs; a second goodbye does not extend it. Sound.
- **Room handshake admission races.** `complete_room_replacement`, the
  `active_for == expected_room` re-check and `admit_to_room` run back to back
  after the admission await; the post-loop drains of `start_call` and
  `reconcile_room_call` happen before `leave_room`. Sound.
- **Ghost sessions after the refactor.** `open_session`, `open_room_session` and
  `accept_incoming_session` cancel ahead of their connect results (biased) and
  `initialize_session` re-checks the iteration inside the `admit` turn
  (`Admission::Stopped`). The previous hunt's fix holds in the new layout.
- **Design note, not reachable in a test:** a control-stream write blocked on
  QUIC flow control (a peer that stops reading) would keep a session worker from
  observing `stop_session` until the write completes. Control frames are far too
  small to fill the peer's receive window inside a test's lifetime.

## Test runs

Default nextest profile (`retries = 4`, so five consecutive failures per test
per run), from the repository root:

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core \
  --test core_integration_test --features integration-testing -E 'test(race_audit_)' --no-fail-fast
```

| Run | Condition | session-1 | session-2 | session-3 | Summary |
|---|---|---|---|---|---|
| 1 | idle | TRY 1–4 seen FAIL | TRY 1–3 seen FAIL | 5/5 FAIL | output truncated after 60 lines |
| 2 | idle | 5/5 FAIL | 5/5 FAIL | 5/5 FAIL | `3 tests run: 0 passed, 3 failed` (73.8 s) |
| 3 | every core busy | 5/5 FAIL | 4/5 FAIL + 1 harness precondition | 5/5 FAIL | `3 tests run: 0 passed, 3 failed` (71.0 s) |
| 3b | every core busy, session-2 after the precondition fix | — | 5/5 FAIL | — | `1 test run: 0 passed, 1 failed` (74.8 s) |
| fix | idle, candidate fixes applied | PASS | PASS | PASS (after the cleanup fix) | `3 tests run: 2 passed, 1 failed`, then `1 passed` |
| 4 | idle, production code reverted | 5/5 FAIL | 5/5 FAIL | 5/5 FAIL | `3 tests run: 0 passed, 3 failed` (59.5 s) |
| 5 | idle, session-2 after moving the ringtone cleanup | — | 5/5 FAIL | — | `1 test run: 0 passed, 1 failed` |

Every failure above is the documented assertion except the one session-2 try
noted in the table; no try failed on a timeout, a panic elsewhere or a
precondition (other than that one).

## Resolution: session-3

Fixed by phase 1 of the [fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md#phase-1-no-resource-owner-awaits-the-frontend): every frontend observation goes through one dispatcher owned by the handle (`FrontendEvents`, `internal/frontend_events.rs`), which invokes callbacks in emission order and never makes the emitting task wait for the answer. `shutdown()` flushes the invocations last and never waits for the frontend. See [frontend-callbacks-pin-resource-owners](../../solutions/runtime-errors/frontend-callbacks-pin-resource-owners-2026-12-18.md). The session worker now emits the terminal `CallEnded`, the session-error `CallEnded` and `Inactive` without awaiting them, so the manager drain joins it at once.

Regression tests: `race_audit_session_shutdown_waits_for_parked_call_ended_callback` and the system test `test_race_audit_shutdown_acked_while_call_ended_callback_is_parked` (both pass unchanged), plus `frontend_events_parked_frontend_holds_no_call_room_or_shutdown`, which parks every observation kind at once.

## Resolution: session-1 and session-2

Fixed by phase 4 of the
[fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md#phase-4-one-deadline-per-offer-and-offer-scoped-answers-in-telepathysession3).

- **One deadline per offer (session-1).** The callee records each peer's offers
  (`IncomingOffers`) and fixes an offer's deadline at its first receipt on any session,
  a deferred candidate's buffered `Hello` included. A `Hello` past its deadline, or
  one whose withdrawal is already known, is discarded before it prompts. The prompt, a
  transferred prompt and the parked-prompt reaper all wait for that same deadline; the
  caller stores its deadline with the offer and keeps it on re-drive. Solution:
  [offer-deadline-restarted-per-session](../../solutions/runtime-errors/offer-deadline-restarted-per-session-2026-12-18.md).
- **Offer-scoped answers in `telepathy/session/3` (session-2).** `HelloAck`, `Reject`
  and `Busy` carry the `offer_id` they answer, and the caller ignores any other; a
  caller that hangs up or times out sends `Withdraw { offer_id }`. On prompt expiry the
  callee releases the slot, then sends `Reject { reason: Unanswered }`, so the caller
  ends at once with "did not respond". The callee's window stays `HELLO_TIMEOUT` from
  receipt; the caller's is 2 s longer (plus 10 s with a ringtone). Solution:
  [offer-answers-not-scoped-to-their-offer](../../solutions/runtime-errors/offer-answers-not-scoped-to-their-offer-2026-12-18.md).

Both reproductions in `call/offer_protocol.rs` now pass unchanged apart from sharing
the scripted peer (`scripted_peer.rs`). Regression tests in `call/offer_protocol.rs`:
`offer_protocol_redriven_offer_keeps_the_callers_first_deadline`,
`offer_protocol_transferred_prompt_keeps_the_callees_first_deadline`,
`offer_protocol_parked_prompt_expires_at_the_offers_first_deadline` (C13);
`offer_protocol_late_answers_for_an_earlier_offer_leave_the_current_offer_ringing`
(C14); `offer_protocol_caller_hang_up_withdraws_its_offer_by_id`,
`offer_protocol_withdraw_closes_only_the_prompt_for_its_offer`,
`offer_protocol_withdrawn_offer_buffered_on_a_candidate_never_prompts` (C15);
`offer_protocol_session_2_peer_is_refused_in_both_directions` (C16); and
`offer_protocol_unanswered_prompt_ends_the_callers_offer_as_not_answered`.
