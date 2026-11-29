---
title: Glare Replacement Loses the Call Offer on Either Side
date: 2026-11-29
category: docs/solutions/runtime-errors/
module: telepathy-core session and call lifecycle
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "Caller ends with 'did not accept the call because the session was stopped' while the callee still holds an open prompt"
  - "Callee is prompted a second time for a call it already accepted"
  - "System test test_session_simultaneous_dial_then_call fails intermittently on the clean profile"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - accept-prompt
  - session-collision
  - call-slot
tags: [session-collision, glare, accept-prompt, prompt-transfer, goodbye, concurrency]
---

# Glare Replacement Loses the Call Offer on Either Side

## Problem

In a simultaneous dial, either peer's dial can replace the session that carries
the caller's offer. The caller is expected to re-drive its still-pending offer
on the replacement, and the callee adopts its open prompt there. Three orderings
broke that hand-off (CI runs 46290125181 and 46298150942):

1. **Caller gave up too early (sweep 1).** The callee ended the losing session
   with `Goodbye(SessionStopped)` and closed it. The caller waited a fixed
   500ms for the replacement session, but over a relay the callee's dial took
   ~800ms to finish on the caller's side. The caller ended the call and
   released its pending slot, so nothing re-drove the offer and the callee's
   accepted, parked prompt expired.
2. **Accepted answer lost (sweep 0).** The callee accepted on the losing
   session within a millisecond of its own dial replacing it. The accepted
   negotiation died with that session (no `Connected`, no `CallEnded`), the
   caller re-drove the offer, and the replacement raised a second prompt.
3. **Accepted answer lost to the caller's replacement (run 46298150942, sweep
   0).** The caller's own dial won. The callee had already accepted and
   connected on the losing session, but the caller replaced that session before
   reading the HelloAck. The callee's call ended on the caller's goodbye, the
   caller re-drove the offer, and the callee was prompted again.

## Solution

- `GoodbyeReason::SessionReplaced` tells the peer that the session lost a
  collision to the sender's own dial, which is already established on the
  sender's side. A caller that receives it waits for the replacement until its
  own HelloAck deadline (the same window the callee parks the prompt for),
  instead of the 500ms grace still used for a plain session stop. The wait also
  honors `end_call` and `stop_session`.
- The replaced session finishes its stream after that goodbye and waits up to
  1s for the peer to acknowledge it before the connection drops. Dropping a
  QUIC connection discards data the peer has not read, which otherwise turns
  the goodbye into a bare transport error.
- `AcceptedAnswerRegistry` records the user's answer while the accepted
  negotiation runs. When the replacement receives the re-driven offer, it
  applies that answer without prompting, within the offer window, if either a
  collision replaced the answering session (whichever dial won) before its call
  delivered `Connected`, or the caller's `SessionReplaced` goodbye ended that
  call. The caller only sends that goodbye while it is still waiting for the
  HelloAck, so its side of the call never connected.

Covered by `callee_replacement_keeps_caller_offer_until_slow_replacement_installs`,
`accept_on_session_replaced_by_own_dial_answers_redriven_call`, and
`accept_on_session_replaced_by_caller_dial_answers_redriven_call` in
`call_lifecycle.rs`; each fails on the previous code with the CI symptom. The
goodbye-ended variant of ordering 3 needs the caller to hold off reading a
HelloAck that has already arrived, which the in-process harness cannot arrange;
the system test covers it.

## Limits

- If the callee's HelloAck reaches the caller before the caller's own
  replacement installs, the caller's call starts on the losing session and
  ends with it. That ordering is not re-driven.
- A re-driven offer that reaches the replacement while the losing session's
  accepted call still holds the slot gets `Busy`.
- In ordering 3 the goodbye and the re-driven Hello travel on different
  connections. If the Hello is handled first, the callee is still prompted
  again.

