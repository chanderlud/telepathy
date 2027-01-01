---
title: A Public Call Start Acquires the Slot and Notifies the Session in One Directory Turn
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: telepathy-core directory and call start
problem_type: race-condition
component: service_object
severity: medium
symptoms:
  - "Right after a crossing call with a contact ends, the contact is called again although the user placed no second call"
  - "start_call returns Ok(()) and no call is ever placed or reported"
  - "The accept prompt for the peer's offer stays open on an idle call slot after the user backed out of their own call; accepting it does nothing"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - directory
  - call-slot
  - session
tags: [start-call, directory-turn, call-slot, provisional-reservation, concurrency]
---

# A Public Call Start Acquires the Slot and Notifies the Session in One Directory Turn

Findings: [directory-1, directory-2 and directory-3](../../findings/2026-12-18-network-race-audit/directory.md).

## Problem

`start_call_with_operation` used two directory turns. `reserve_call` validated the
current session and acquired or matched the call slot; `hand_off_call`, a later turn,
notified the session. Between them the reservation was *provisional*: the slot was
pending for the peer, but no session knew about it. On native the gap was a
reschedule; on the web build it held `init_web_audio().await`.

Everything that could happen in that window needed special handling, and three
interleavings got it wrong:

- **The peer's offer connected on the provisional generation** (a crossing call).
  The late hand-off then notified whatever session was current, which stored a
  start permit that the idle loop consumed after the call ended, placing a new call
  (directory-1).
- **A second start matched the provisional generation** and was answered
  `InProgress`, a promise that a session was already negotiating. When the first
  start was then cancelled, `cancel_call` released the generation and no call
  existed, although the second caller held `Ok(())` (directory-2).
- **The first start was cancelled after the peer's offer had matched it** and
  opened the user's prompt. `cancel_call` released the generation the prompt was
  backed by, leaving the prompt open on an idle slot that `end_call` could no
  longer reach (directory-3).

The provisional marker, `cancel_call`, the hand-off's closed-directory fallback and
the start's `turn_or_undo` undo existed only to manage this window.

## Solution

One directory turn does the whole start. `DirectoryState::start_call` validates the
current session, acquires or matches the slot, installs the web build's audio input
and notifies the session with the generation it acquired or matched. Nothing is left
between turns, so nothing can be displaced:

- A cancellation observed before the turn is a no-op. After the turn the session
  owns the call, and the user ends it with `end_call`. The app already calls
  `endCall()` after `cancelCurrentStartOperation()`.
- A requester that goes away before its turn ran leaves nothing behind: the turn
  checks that its reply is still awaited before it changes anything. A requester
  that goes away after its turn ran changes nothing, because the session owns the
  call.
- `provisional_start`, `clear_provisional`, `cancel_call`, `hand_off_call` and the
  start's undo are deleted. `turn_or_undo` stays for the negotiation reservations,
  whose callers still own a release.
- The outgoing negotiation adopts the pending generation the start acquired and
  owns its release from there, exactly as it did after a hand-off. A replacement
  session re-drives the pending call with its generation, as before.

On the web build the start opens the microphone before the turn
(`AudioDevices::stage_call_input`) and the turn installs it into the input slot,
which is now a standard mutex so the turn stays await-free. The start checks the
slot first, so one the slot obviously refuses never opens the microphone.

## Why This Works

Every directory turn is synchronous, so the session is notified in the same
critical section that decided the slot was available for it. The interleavings the
provisional window allowed no longer have a window: a peer's offer that matches the
pending generation finds a session that is already dialing, and a second start finds
a call the session owns (`InProgress`). A cancellation can only land before the
turn, where it changes nothing, or after it, where it is the user's `end_call`.

## Prevention

- Decide and hand off in one turn. If a resource is acquired for an actor, notify
  the actor in the same turn; an owned-but-not-handed-off state needs an undo path
  for everything that can happen in between, and the audit found three.
- Do asynchronous setup before the turn and install its result inside the turn.
  The turn itself must stay await-free (actor plan, admission rule 4).
- Regression tests: `start_on_an_idle_slot_acquires_and_notifies_the_session_with_its_generation`,
  `start_matching_pending_outgoing_reports_in_progress_without_a_second_permit`,
  `start_matching_a_pending_offer_answers_only_that_offer`,
  `start_without_a_session_or_slot_changes_nothing` and
  `start_on_a_drained_or_closed_directory_reports_no_session` (`rust/telepathy-core/src/engine/directory/mod.rs`);
  `start_dropped_before_its_turn_ran_under_a_full_mailbox_places_no_call` and
  `start_dropped_after_its_turn_ran_still_hands_the_call_to_the_session`
  (`rust/telepathy-core/src/engine/directory/tests/task/mailbox.rs`); `race_audit_directory_start_cancelled_while_the_peer_calls_leaves_no_prompt_on_an_idle_slot`
  (coverage C8). Two end-to-end tests for the old two-turn start were removed on 2026-12-26. They
  could not reach the old interleaving, and passed with its bug put back.
- The stale permit the old hand-off could leave has its own entry:
  [A Start Permit Must Carry the Call-Slot Generation It Was Issued For](start-permit-carries-its-slot-generation-2026-12-18.md).
