---
title: Glare Replacement Loses the Call Offer
date: 2026-11-29
category: docs/solutions/runtime-errors/
module: telepathy-core session and call lifecycle
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "Caller ends with 'did not accept the call because the session was stopped' while the callee still holds an open prompt"
  - "Callee is prompted a second time for a call it already accepted"
  - "Caller ends with '<callee> is busy' right after the callee accepted"
  - "System test test_session_simultaneous_dial_then_call fails intermittently on the clean profile"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - accept-prompt
  - session-collision
  - call-slot
tags: [session-collision, glare, accept-prompt, prompt-transfer, goodbye, offer-id, concurrency]
---

# Glare Replacement Loses the Call Offer

## Problem

In a simultaneous dial, one peer's dial replaces the session that carries the
caller's offer (the peer that sorts first wins on both sides). The caller is
expected to re-drive its still-pending offer on the replacement, and the callee
to carry its prompt or answer over. CI runs 46290125181 and 46298150942 showed
several orderings where the offer was lost:

1. **Caller gave up too early.** The callee's dial won and the callee ended the
   losing session with `Goodbye(SessionStopped)`. The caller gave the
   replacement 500ms, but over a relay the callee's dial took ~800ms to finish
   on the caller's side, so the caller ended the call and never re-drove it.
2. **Answer lost with the replaced session.** The callee accepted on the losing
   session just as a dial replaced it. The accepted negotiation died with that
   session, the caller re-drove the offer, and the callee was prompted again.
3. **Call started on the losing session.** The callee's HelloAck reached the
   caller before either side's winning dial landed, so the call started on the
   losing session and ended with it.
4. **Busy.** The re-driven offer reached the callee while its accepted call on
   the losing session still held the call slot, and was answered `Busy`.
5. **Hello before goodbye.** The re-driven Hello and the caller's goodbye travel
   on different connections, so the callee could see the re-driven offer with
   nothing telling it the old call was superseded.

## Solution

> **Updated 2026-12-22.** The user's acceptance is now part of the offer's record and ends with its
> call ([details](acceptance-outlives-its-call-2026-12-22.md)). An accepted call whose session is
> replaced keeps its slot until the caller re-drives the offer, so the frontend no longer sees it end
> ([details](accepted-call-ends-during-collision-2026-12-22.md)). Every session that ends now waits up
> to a second for its last messages to arrive, which used to apply only to a replacement goodbye.

- **Offer ids.** `Hello` carries an `offer_id`. A call re-driven on a collision
  replacement keeps its call-slot generation and therefore its offer id; a new
  call gets a fresh one. The callee records the offer id when the user accepts
  in `IncomingOffers` and answers a `Hello` with the same id on another session
  without prompting, within the offer window (`HELLO_TIMEOUT`). The acceptance
  stands only while a lost session is the reason the call stopped (orderings 2
  and 5). A new call from the same peer still prompts.
- **Hold the HelloAck for a winning dial.** `InFlightDials` tracks our outbound
  dials until they fail or their session has resolved its collision. A peer
  whose own dial is still connecting and will win the tiebreaker neither sends
  nor acts on a HelloAck until that dial lands or fails (bounded by
  `WINNING_DIAL_WAIT`). If it lands, the losing session is torn down and the
  offer is re-driven on the replacement (ordering 3).
- **Wait instead of Busy.** An incoming direct offer that finds the slot held by
  an active call with the same peer knows that call belongs to a replaced
  session, since the current session is the one negotiating. It waits up to
  `SUPERSEDED_CALL_RELEASE_TIMEOUT` for that call to end before answering Busy
  (ordering 4).
- **`GoodbyeReason::SessionReplaced`.** A session replaced by its own side's
  dial says so, finishes its stream, and waits up to 1s for the peer to
  acknowledge the goodbye (dropping a QUIC connection discards unread data). A
  caller that receives it waits for the replacement until its own HelloAck
  deadline instead of the 500ms grace still used for a plain stop (ordering 1).

## Tests

In `call/glare/winning_dial.rs` unless noted, each built to force one ordering
deterministically:

- `offer_protocol_caller_keeps_its_offer_until_a_slow_replacement_arrives` in
  `call/offer_protocol/` (1)
- `accept_on_session_replaced_by_own_dial_answers_redriven_call` and
  `accept_on_session_replaced_by_caller_dial_answers_redriven_call` (2)
- `caller_holds_hello_ack_while_its_winning_dial_connects` and
  `callee_holds_hello_ack_while_its_winning_dial_connects` (3)
- `redriven_call_waits_for_superseded_accepted_call_instead_of_busy` (4)
- `redriven_offer_reconnects_a_callee_that_already_accepted` (5)

## Bounds

The holds and waits are time-bounded. If a winning dial neither lands nor fails
within `WINNING_DIAL_WAIT` (5s), the call proceeds on the current session. A
superseded call that has not ended within `SUPERSEDED_CALL_RELEASE_TIMEOUT`
(2s) still gets Busy.
