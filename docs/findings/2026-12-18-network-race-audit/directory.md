---
title: Network race audit — directory (peer map, reservations, availability, drain)
date: 2026-12-18
module: telepathy-core
tags: [race-condition, directory, call-slot, start-call, provisional-reservation, integration-tests]
problem_type: race-condition
---

# Network race audit: directory

Scope: `rust/telepathy-core/src/internal/directory/` (mod.rs, state.rs, candidates.rs,
prompts.rs, availability.rs, continuity.rs, collision.rs), read together with the facade
(`internal.rs` `start_call_with_operation`, `end_call`, `stop_session`, `shutdown`) and
`runtime/manager/iteration.rs` that drive it. Branch `codex/network-race-audit-directory`
on `master` @ `cbbe3e6e` (the actor refactor, PRs #134–#136, merged the same day).
Tests: `rust/telepathy-core/tests/core_integration_test/race_audit_directory.rs`.

All three confirmed findings live in the same window the plan calls the *provisional*
reservation: `DirectoryState::reserve_call` has acquired the pending slot for a public
start, but `DirectoryState::hand_off_call` has not yet notified the session (plan
"Admission and backpressure" rule 4: "Until handoff, keep a new public start reservation
provisional … Revalidate at handoff"). The window is microseconds on native (the caller
is rescheduled between the two directory turns) and an `init_web_audio().await` long on
the web build. Every directory turn is synchronous, so the tests hold the caller between
the two turns by polling the public `start_call_with_operation` future once with a no-op
waker while both runtime workers are blocked by sleeping tasks; a preempted caller sits in
exactly that state.

| ID | Status | Where | Mechanism | Test | Attempts failed |
|---|---|---|---|---|---|
| directory-1 | Confirmed | `state.rs` `DirectoryState::hand_off_call` | the hand-off notifies whatever session is current without revalidating that the slot still holds the reservation; a reservation the peer's matched offer already connected on leaves a stale `start_call` permit that places a new call after the peer hangs up | `race_audit_directory_hand_off_after_matched_offer_connects_places_a_stale_start` | 15/15 (3 runs) |
| directory-2 | Confirmed | `state.rs` `DirectoryState::reserve_call` (`MatchedPendingOutgoing` arm) | a second public start that matches a *provisional* generation is answered `InProgress`, so `start_call` returns `Ok(())`; when the first start is then cancelled, `cancel_call` releases the generation and no call exists | `race_audit_directory_concurrent_start_matches_a_provisional_reservation_and_never_calls` | 15/15 (3 runs) |
| directory-3 | Confirmed | `state.rs` `DirectoryState::cancel_call` + `reserve_incoming` | a cancelled start releases the generation it acquired even though the peer's incoming offer has matched that generation and opened the user's prompt; the prompt is orphaned on an idle slot and accepting it fails without any call-state callback | `race_audit_directory_cancelled_provisional_start_orphans_the_matched_offer_prompt` | 15/15 (3 runs) |

## directory-1: a hand-off whose reservation was displaced stores a stale `start_call` permit

### Where

`rust/telepathy-core/src/internal/directory/state.rs`, `DirectoryState::hand_off_call`
(lines 677–692 on `cbbe3e6e`): it clears the provisional marker and notifies
`self.sessions.get(&peer)` with `start_call.notify_one()`; the only check is that some
session exists. The caller is `internal.rs` `start_call_with_operation` (line 288), which
reports `Ok(())` when the hand-off returns true.

### Mechanism

The plan's release table and rule 4 require the hand-off to revalidate the reservation.
`reserve_call` returns `Reserved { owner }` with the slot `PendingOutgoing` for the peer
at generation *g*. While the caller is parked, that pending generation is a legitimate
match target: `PendingDirectCallSlot::try_acquire_incoming` returns
`MatchedPendingOutgoing` for the peer's `Hello` (`call/slot.rs` 481–503), the incoming
negotiation opens the user's prompt against it, and `CallSlot::activate_direct_call`
preserves *g* when the call connects. When the parked caller finally runs
`hand_off_call(peer, Some(g))`, the slot is `ActiveDirect` at *g* (or `Idle` once that
call ended): the reservation no longer exists, but the session is current, so it is
notified anyway. `Notify::notify_one` stores a permit that nothing polls while the call
controller runs; the first idle `session_inner` iteration after the call consumes it and
runs `negotiate_outgoing_call`, which acquires a fresh generation and places a call nobody
asked for.

### Trigger

1. A and B hold a session. A taps call: `reserve_call` acquires `PendingOutgoing` *g*;
   A's start is held before its hand-off turn.
2. B calls A. B's `Hello` matches *g*; A's prompt auto-accepts (or the user accepts);
   the call connects on *g* (`ActiveDirect`, generation *g*).
3. A's start resumes: `hand_off_call` notifies the session and returns `Ok(())`.
4. B hangs up. A's controller exits, the slot is released, and A's idle loop finds the
   stored `start_call` permit.

### Symptom

Right after the peer hangs up, the caller places a new outgoing call to them: the peer's
phone rings again with a call the user never placed, and the caller's UI (which was told
`Ok(())` for the original tap) sees a second `Waiting`/`Outgoing`-to-`CallEnded` cycle.

### Reproduction

`race_audit_directory_hand_off_after_matched_offer_connects_places_a_stale_start`
(`nextest` default profile, `retries = 4`): 5/5 attempts in each of three runs, plus
5/5 under 24 busy-loop processes saturating the cores. Failing assertion:

```
directory-1: a hand-off whose reservation the peer's matched offer already consumed must not notify the session: after B hung up, A placed a new call while its own call was still ending (A slot=CallSlotSnapshot { state: PendingOutgoing, direct_peer: Some(PublicKey(97a8…2410)), generation: 2 }, incoming prompts B saw=1); A states=[Connected, CallEnded("", true)], B states=[Connected]
```

Expected: A stays `Idle` and B's prompt count stays at 0 after the hang-up. Observed: A
re-acquired the slot at generation 2 and B's accept prompt opened once.

### Fix direction

In `hand_off_call`, revalidate in the same turn that `call_slot.snapshot() == owner`
(state, peer and generation) before notifying; when the reservation was displaced, do not
notify. Returning `Ok(())` is then reasonable when a call with the peer is already up, and
`NoSessionForContact` when the slot is idle because the session went away.

### Validated against a candidate fix

Yes — `hand_off_call` skips the notification when the current snapshot differs from
`owner`; the test passes and the existing directory, `call_lifecycle`,
`race_call_negotiation` and `race_state_lifecycle` suites (92 tests) still pass.

## directory-2: a second start that matches a provisional reservation is told a call is in progress

### Where

`state.rs` `DirectoryState::reserve_call` (lines 650–673): the
`CallSlotAcquireResult::MatchedPendingOutgoing` arm returns `CallReservation::InProgress`
without comparing the matched snapshot with `self.provisional_start`. `internal.rs`
`start_call_with_operation` (line 264) turns `InProgress` into `Ok(())` ("the session
task has already consumed the original notification and is negotiating this outgoing
call"). `DirectoryState::cancel_call` (lines 696–706) releases the provisional
acquisition when the first start observes cancellation.

### Mechanism

`InProgress` is a promise that some session is negotiating the call. For a generation that
is still provisional no session has been notified, so the promise is only true if the
first start eventually hands off. The plan's release table lets a cancelled start release
"only its own uncommitted acquisition", which is exactly the generation the second start
was told was in progress; once that happens the second caller holds an `Ok(())` for a
call that does not exist and will never emit a call-state callback. The plan's rule
"Preserve `CallAlreadyActive` on contention" describes this case: two starts contend for
one pending generation before either reached the session.

### Trigger

1. A taps call (`start_call_with_operation`); `reserve_call` acquires *g*; the start is
   held before its hand-off.
2. The operation is cancelled (the UI navigated away), but the caller has not resumed.
3. A second `start_call` for the same contact matches *g*: `InProgress` → `Ok(())`.
4. The first start resumes, observes the cancellation and runs `cancel_call`: *g* is
   released, nothing was notified, the slot is `Idle`.

### Symptom

`start_call` returns success and nothing ever happens: no `Waiting`, no `Outgoing`, no
`CallEnded`. A UI that shows its calling screen on `Ok(())` stays there until its own
timeout.

### Reproduction

`race_audit_directory_concurrent_start_matches_a_provisional_reservation_and_never_calls`:
5/5 attempts in each of three runs, 5/5 with the cores saturated. Failing assertion:

```
directory-2: a start that matches a provisional reservation must not report success for a call that never happens: second start returned Ok(()), A slot after the first start's cancellation=CallSlotSnapshot { state: Idle, direct_peer: None, generation: 1 }, A states=[], B states=[]
```

Expected: the second start fails with contention or a call is in flight afterwards.
Observed: `Ok(())` with an idle slot and no call states on either side.

### Fix direction

In `reserve_call`, take the match through `try_acquire_or_match_with_snapshot` and
answer `Busy` (`CallAlreadyActive`) when the matched snapshot equals
`provisional_start`; alternatively let the second start wait for the provisional
reservation to resolve (hand off or cancel) before deciding. Either keeps `InProgress` for
a generation a session actually owns.

### Validated against a candidate fix

Yes — `reserve_call` answers `Busy` for a match against `provisional_start`; the test
passes and the 92 existing tests listed above still pass.

## directory-3: a cancelled start releases the generation an open accept prompt depends on

### Where

`state.rs` `DirectoryState::cancel_call` (lines 696–706) releases `owner` whenever it
was the provisional marker; `DirectoryState::reserve_incoming` (lines 535–554) lets an
incoming `Hello` match the provisional generation (`PendingDirectCallSlot::try_acquire_incoming`
in `call/slot.rs` 481–503 hands back a slot with no `release_snapshot`: "In simultaneous
dial, outgoing negotiation still owns the matching generation"). The prompt opens in
`session/negotiation/incoming.rs` `negotiate_incoming_call` (lines 159–191); the failed
activation is `call/controller/mod.rs` `call_handshake` (lines 108–137,
`call_handshake_slot_transition_failed`).

### Mechanism

An incoming offer that matches a pending outgoing generation owns no release right and
relies on the outgoing side to keep the slot until the offer resolves (release table,
"Incoming negotiation: A match against pending outgoing leaves release to the outgoing
side"). For a provisional generation the outgoing side is a public start that has not
reached the session and may still be cancelled. `cancel_call` releases "its own
acquisition" by snapshot, which is the very generation the open prompt is backed by. The
user then accepts: `answers().record`, `calls.setup`, `HelloAck` is sent, and
`activate_direct_call` finds the slot `Idle`; the handshake returns
`CallAlreadyActive` before `run_direct_call`, the error is not session-critical, so the
session continues and no `CallEnded` is emitted on the callee.

### Trigger

1. A taps call; `reserve_call` acquires `PendingOutgoing` *g*; the start is held before
   its hand-off.
2. B calls A. B's `Hello` matches *g* and opens A's accept prompt (`PendingAcceptProbe`
   `wait_opened`); the slot is still `PendingOutgoing` *g*.
3. A's operation is cancelled; the start resumes and runs `cancel_call(Some(g))`: *g* is
   released while the prompt is open.
4. The user accepts.

### Symptom

The callee's accept prompt is open on an idle call slot. Accepting it does nothing visible
on the callee (no `Connected`, no `CallEnded`; the call screen stays), while the caller
is told `HelloAck` and starts a call whose far end never arrives ("The call ended
unexpectedly" on the caller in the reproduction). Declining still works.

### Reproduction

`race_audit_directory_cancelled_provisional_start_orphans_the_matched_offer_prompt`:
5/5 attempts in each of three runs, 5/5 with the cores saturated. Failing assertion:

```
directory-3: a cancelled start must not release the pending generation an open offer prompt depends on: A slot after the cancellation=CallSlotSnapshot { state: Idle, direct_peer: None, generation: 1 }, A never reached Connected after accepting; A states=[], B states=[Connected, CallEnded("The call ended unexpectedly", false)]
```

Expected: the slot stays `PendingOutgoing` for the peer while the prompt is open and the
accepted call connects. Observed: `Idle` after the cancellation, no callee call state at
all after accepting.

### Fix direction

Make the match transfer the marker: in the `reserve_incoming` turn, when the acquired
slot matched the current provisional generation, clear `provisional_start` (the offer now
carries the user's intent; a later hand-off is consumed by the prompt as acceptance, which
is today's behaviour for a start that lands during a prompt). Then make `cancel_call`
release only when `clear_provisional` actually cleared the marker for this request.

### Validated against a candidate fix

Yes — `reserve_incoming`'s turn clears `provisional_start` when it matched the
provisional generation, and `cancel_call` releases only a marker it cleared; the test
passes and the 92 existing tests listed above still pass.

## Resolution

Resolved on `codex/network-race-fix-directory-turn` (phase 2 of the
[fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md)). The
candidate fixes above were not taken; the provisional window they patched is gone.

- **One turn.** `reserve_call` and `hand_off_call` are merged into
  `DirectoryState::start_call`: it validates the current session, acquires or
  matches the slot, installs the web build's audio input and notifies the session,
  with no await. `provisional_start`, `clear_provisional`, `cancel_call`, the
  start's `turn_or_undo` undo and the closed-directory fallbacks are deleted. A
  cancellation before the turn is a no-op; after it the session owns the call.
- **Generation-tagged permit.** `SessionState::request_start_call(owner)` records
  the slot generation, and `start_call_requested(&call_slot, purpose)` discards a
  permit whose generation no longer holds the slot pending. This closes the stale
  permit route of directory-1 and retires the `start_call` drain in
  `room_handshake`.
- **Web build.** `AudioDevices::stage_call_input` opens the input before the turn
  and `StagedCallInput::install` installs it inside the turn; the input slot is a
  standard mutex. The start checks the slot before opening the microphone.

Solutions: [A Public Call Start Acquires the Slot and Notifies the Session in One
Directory Turn](../../solutions/runtime-errors/public-call-start-in-one-directory-turn-2026-12-18.md)
and [A Start Permit Must Carry the Call-Slot Generation It Was Issued
For](../../solutions/runtime-errors/start-permit-carries-its-slot-generation-2026-12-18.md).

Regression tests:

| Test | Guards |
|---|---|
| `race_audit_directory_hand_off_after_matched_offer_connects_places_a_stale_start` | directory-1, kept as an end-to-end guard of the single turn (its interleaving can no longer be set up) |
| `race_audit_directory_concurrent_start_matches_a_provisional_reservation_and_never_calls` | directory-2, kept as an end-to-end guard (second start reports `InProgress` for a call the session owns) |
| `race_audit_directory_start_cancelled_while_the_peer_calls_leaves_no_prompt_on_an_idle_slot` | C8, replaces the directory-3 reproduction: a crossing start that is cancelled and hung up leaves idle slots and no open prompt |
| `race_audit_directory_start_matching_an_answered_prompt_places_no_call_after_hang_up` | C7: a start that matches an answered prompt places no call after the hang-up |
| `start_on_an_idle_slot_acquires_and_notifies_the_session_with_its_generation`, `start_matching_pending_outgoing_reports_in_progress_without_a_second_permit`, `start_matching_a_pending_offer_answers_only_that_offer`, `start_without_a_session_or_slot_changes_nothing`, `start_on_a_drained_or_closed_directory_reports_no_session` (`directory/state.rs`) | C6: the merged turn's acquire, match pending outgoing, match pending incoming, no session and closed directory paths |
| `start_dropped_before_its_turn_ran_under_a_full_mailbox_places_no_call`, `start_dropped_after_its_turn_ran_still_hands_the_call_to_the_session` (`directory/tests.rs`) | a requester that goes away on either side of its turn |

## Investigated and ruled out

- **`CallReservation::Wait` lost publication.** `reserve_call` subscribes to the
  availability `watch` in the same turn as the `is_waiting` decision; `publish`,
  `begin_direct_attempt`, `complete_direct_attempt`, candidate hand-off/release and
  `drain`/`close` all bump it, and a dropped sender ends `changed()` with an error, after
  which `reserve_call` on the closed directory answers `NoSession`. A waiting start wakes on
  drain, manager restart and an unexpected directory exit; it ends with
  `NoSessionForContact`, never hangs.
- **`DirectoryTask::run` completion polling.** The `if !completions.is_empty()` guard
  re-registers the `FuturesUnordered` waker on every loop iteration; a lease dropped while
  the mailbox is full is observed on the next poll. No lost wakeup.
- **`turn_or_undo` / `Unclaimed` on dropped replies.** A requester dropped before the
  reply runs `undo` inside the turn; one dropped after delivery runs it on the receiver's
  drop. `reserve_call`, `reserve_outgoing` and `reserve_incoming` release only the exact
  generation.
- **`release_pending` across drain and closure.** The cell keeps the slot with the caller
  when the turn never runs; an incoming acquisition is released when the directory is
  closed, an outgoing one stays with its owner, matching the release table.
- **Stale `retire`/`stop_peer`/`drain` touching a successor's pending call.** `retire`
  checks relation and `prompts.holds`; `drain` clears pending only after detaching every
  session in the same turn; `stop_peer` runs before or after the iteration's drain (a
  contact removal restarts the iteration), never against a live successor.
- **`CurrentDirectory` swap during restart.** Iterations run serially; the new handle is
  installed after the old directory closed and was withdrawn. Operations holding the old
  handle get `NoSession`/`RuntimeNotReady`/`DirectoryClosed` defaults, never a stale apply.
- **`hand_off_call` after the session died** (no replacement): `retire` released the
  reservation, `hand_off_call` finds no session and returns `NoSessionForContact`. Consistent.
- **`end_call` on a provisional reservation**: the stored `end_call` permit carries the
  reservation's generation; the negotiation it later starts is hung up by it. The only
  effect is `end_call` waiting up to its 5 s fallback while the start is parked.
- **Withdrawn-offer record vs. a replacement session.** A stale record makes a new
  `session_outer` write one plain `Goodbye` that the peer's idle loop logs as
  `session_message_unexpected` (or uses to close a parked prompt, which is its purpose); a
  new offer clears it. No user-visible effect found.
- **`DirectoryState::drop` on a panicking turn** does not clear the pending slot or close
  prompts; the prompt expiry (10 s) and the session's `stop_session` arm heal both. Panic
  paths are not reachable through the public API, so no test.

## Test runs

From the worktree root on `cbbe3e6e` plus this branch's test file:

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test \
  --features integration-testing --no-fail-fast -E 'test(race_audit_)'
```

Default nextest profile (`retries = 4`, five attempts per test). Three separate runs of
the final test file: `Summary [26.986s] 3 tests run: 0 passed, 3 failed`,
`Summary [28.061s] 3 tests run: 0 passed, 3 failed` (24 busy-loop processes on 20 cores),
`Summary [26.808s] 3 tests run: 0 passed, 3 failed` (after reverting the candidate fix).
Every one of the 45 attempts failed on its own finding assertion; no attempt hit a
precondition, a harness error or a slow timeout. Earlier revisions of the tests (multi-thread
runtime without worker parking) failed every one of 50 attempts under normal load, but
under saturation one attempt in 15 completed its first poll before the test expected it
to park, which is a harness artefact; the final tests park the workers around the manual
poll so that cannot happen.

Candidate fix validation (production sketch, reverted with `git checkout`):
`Summary [12.092s] 92 tests run: 92 passed` for
`test(directory) | test(call_lifecycle) | test(race_call_negotiation) | test(race_state_lifecycle) | test(race_audit_)`.
