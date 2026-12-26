---
title: A Dial Collision Ended an Accepted Call on Screen While It Went On
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-core call slot and session directory
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "The callee's frontend receives Connected, CallEnded and Connected for one accepted call"
  - "The call screen closes but the microphone stays open"
  - "The app stays on Connecting after the session is lost during device setup"
  - "A call ends without CallEnded when another session replaces its own"
  - "end_call returns after five seconds while the call waits for its caller"
  - "A failed setup on a replaced session hides the call that its replacement connected"
  - "The caller hears the call connect and end after the callee hung up during setup"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/directory/continuity.rs
  - rust/telepathy-core/src/internal/directory/state.rs
  - rust/telepathy-core/src/internal/call/slot.rs
  - rust/telepathy-core/src/internal/call/controller/mod.rs
  - lib/core/utils/unseen_call.dart
tags: [session-collision, glare, call-slot, call-state, re-drive]
---

# A Dial Collision Ended an Accepted Call on Screen While It Went On

> **Update, 2026-12-26.** The call slot now holds the prompt, the acceptance, the held call and the
> user's own offer. The types named here are gone and the rules still hold. See
> [answer-lost-while-the-caller-reconnects](answer-lost-while-the-caller-reconnects-2026-12-26.md).

Finding: [SEC-001](../../findings/2026-12-19-security-audit/SEC-001-replaying-an-accepted-offer-id-after-the-call-en.md).

## Problem

When a dial collision replaced the session under an accepted call, the callee reported the call as
ended, then answered the caller's re-driven offer and reported it connected. The app returns to idle
on `CallEnded` and ignored a `Connected` while it showed no call. The call went on with nothing on
screen. No attacker was needed.

## Solution

An accepted call whose session is lost keeps its slot in `AwaitingRedrive`, under the same
generation. `HeldCalls` owns the wait and the end message, and whoever takes the call out resolves
it, so that happens once.

| What happens | Result |
|---|---|
| The caller sends the same offer on another session | The call continues and the frontend hears nothing |
| The user hangs up | The slot is free when `end_call` returns, with no event |
| The acceptance expires, the caller withdraws, the contact is removed or the manager stops | The slot is released, then the frontend gets one `CallEnded` |

- The wait ends with the acceptance, at most ten seconds after the user's answer. A fixed two seconds
  was too short, because over a relay the caller can take longer to finish the replacement. A session
  lost after that ends the call at once.
- The wait runs on a task of its own. A deferred candidate that carries the re-driven offer is
  promoted only after the old session has finished.
- An offer on the session that was reported lost gets `Busy`.
- An accepted call that has not connected follows the same table. `CallSlot::accept` keeps a
  contact removal or a drain from releasing its slot, and `settle_unconnected` holds or ends it once its
  negotiation stops. Until then only its own offer can take it over, and another one gets `Busy`.
- Only the current session may activate a call (`activate_call`). The replacement of an older one may
  already answer it.
- Whoever releases the slot reports the end, once, and never after the user hung up. `CallSlot::end` does both
  halves: it releases the slot and says whether the frontend has to hear it. A negotiation that leaves the slot
  to a replacement session therefore stays silent. A replaced session whose call cannot be held reports the
  end, because nothing sends that offer again, and so do a contact removal and a drain for a call nobody answered.
- A call the user hung up on cannot become active, and the callee answers an offer only once its call is
  active. A hang-up during device setup therefore declines the offer before any audio starts.
- A connection that waits behind the old session keeps an offer the user accepted until that session is gone.
  Answering it with `Busy` ended the call.
- `Connected` is reported once per call, so a resumed call does not play the sound again.
- As a last resort, `isForUnseenCall` ends a call that connects while the app shows none.

## Tests

`a_call_moves_to_the_replacement_session_without_ending` and the `a_held_call_ends_once_*` tests in
`call/accepted_offers.rs`, and `test/core/utils/unseen_call_test.dart`. The `setting_up` helper keeps
the callee in device setup while the test takes its session away. A scripted caller has to keep the old
streams open when it replaces a session. Dropping them ends the old session first, which is another path.

## Prevention

Give a gap between two owners an owner of its own. Releasing the slot and reporting the end later
would let another call start during the wait and then be ended by the late event.

Record a user's decision on the thing it applies to. A hang-up sent to one session was lost whenever the
call moved to another ([A Hang-Up Permit Must Not Outlive the Call It Was Raised For](end-call-permit-outlives-its-call-2026-12-01.md)).
