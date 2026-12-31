---
title: Hang-Up During a Glare Replacement Leaves the Callee's Prompt Parked
date: 2026-11-29
category: docs/solutions/runtime-errors/
module: telepathy-core session and call lifecycle
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "Callee's accept prompt stays open for about 10 s after the caller hung up"
  - "Callee's immediate join_room returns CallAlreadyActive after the caller cancelled during a simultaneous dial"
  - "Log shows parked_accept_transfer_expired on the callee instead of an immediate cancel"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - accept-prompt
  - session-collision
  - call-slot
tags: [session-collision, glare, accept-prompt, prompt-transfer, goodbye, hang-up, concurrency]
---

# Hang-Up During a Glare Replacement Leaves the Callee's Prompt Parked

> **Update, 2026-12-26.** The call slot now holds the prompt, the acceptance, the held call and the
> user's own offer. The types named here are gone and the rules still hold. See
> [answer-lost-while-the-caller-reconnects](answer-lost-while-the-caller-reconnects-2026-12-26.md).

## Problem

Issue #91. Alice calls Bob while both are dialing each other. Bob sorts first,
so his dial wins: his listener session ends and his open prompt is **parked**,
keeping its pending call-slot generation for the replacement session to adopt
when Alice re-sends her `Hello`. Bob's old session tells Alice with a
replacement goodbye, and Alice's old session waits for the replacement.

If Alice hangs up during that wait, before Bob's winning dial has become a
session on her side, `end_call` ends her old session silently: its stream is
already being torn down, so no goodbye is sent. Her replacement session then
starts with an idle slot and never re-drives the call. Nothing tells Bob the
offer is gone, so his parked prompt holds his call slot until
`PARKED_ACCEPT_TRANSFER_TIMEOUT` (10 s) expires it. Any `join_room` or new
call on Bob's side fails with `CallAlreadyActive` until then.

## Fix

> **Updated 2026-12-18.** In `telepathy/session/3` the withdrawal names its offer. The
> record holds withdrawn offer ids, the replacement session sends `Withdraw { offer_id }`
> for each instead of a plain `Goodbye`, a new offer no longer clears the record, and
> the callee closes a parked prompt only when the withdrawal names its offer. See
> [Offer Answers Were Not Scoped to Their Offer](offer-answers-not-scoped-to-their-offer-2026-12-18.md).

- `Telepathy::end_call` records a **withdrawn offer** for the peer when it ends
  a pending outgoing call (`WithdrawnOffers` in `engine/directory/offers/withdrawn.rs`).
- When the next session to that peer starts, it sends `Goodbye` first if a
  withdrawal is recorded and still inside the offer window. Sending a new
  `Hello` clears the record, because the new offer supersedes it.
- On the callee, a `Goodbye` that arrives on an idle session withdraws a
  parked prompt from that peer (`PendingAcceptTransferRegistry::withdraw`):
  the prompt is cancelled and the retained generation released, the same
  cleanup expiry does. A goodbye with nothing parked is still ignored.

No new message type was needed: `Goodbye` already means "the offer is over",
and an idle session previously ignored it as unexpected.

## The second ordering

The first PR CI nightly with flake reporting (run 46325584578) caught a closer
ordering: Alice's plain goodbye reaches Bob's old session and cancels the
prompt, but Bob's winning dial has replaced that session by the time it
releases the pending slot. `release_pending` keeps the generation for a
replaced session, so the replacement can adopt it, and the prompt guard then
parks the already-cancelled prompt (or the generation leaks). Bob sees the
prompt disappear, but his slot stays held.

A plain `Goodbye` during the prompt is the caller hanging up, so that branch
now disarms the guard and releases this negotiation's generation regardless
of whether the session was replaced. The release is generation-matched, so a
newer call keeps its slot.

`caller_hang_up_racing_callee_glare_win_releases_callee_slot` forces it: the
test holds Bob's session map while his dial queues on it, so the old
session's release queues behind the dial on the fair lock and sees a replaced
session.

## Testing the ordering

`offer_protocol_hang_up_between_sessions_is_withdrawn_on_the_replacement` in
`call/offer_protocol/` forces the lost-hang-up ordering with a scripted callee.
It ends the session that carried the offer, lets the caller hang up, and only then
dials the replacement. The withdrawal must be the first thing the caller says on it,
and the caller can join a room at once.

An early version of the test, with two real peers, called `join_room` on Bob immediately after
Alice's `end_call` returned. That races network delivery of the hang-up even
without glare: `end_call` only waits for the caller's own slot. Wait for the
callee to observe cancellation (as the system scenario does with
`accept_call_canceled`) before asserting the callee's slot is free.
