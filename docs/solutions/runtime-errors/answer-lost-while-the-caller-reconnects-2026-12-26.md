---
title: An Answer or a Hang-Up Was Lost While the Caller's Connection Was Replaced
date: 2026-12-26
category: docs/solutions/runtime-errors/
module: telepathy-core call slot
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "The user accepts a call while the caller reconnects, and nothing happens. Pressing End takes five seconds"
  - "The caller hangs up while its connection is replaced, and the other side keeps ringing"
  - "A held call asks the user again although the user had accepted it"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/call/slot/
  - rust/telepathy-core/src/engine/directory/offers/
  - rust/telepathy-core/src/engine/session/negotiation/incoming/
  - rust/telepathy-core/src/engine/session/idle.rs
tags: [call-slot, prompts, held-calls, hang-up, collisions, race]
---

# An Answer or a Hang-Up Was Lost While the Caller's Connection Was Replaced

Findings: CALL-02, SESS-01, SESS-02 and SESS-08 of the [backend design audit](../../findings/2026-12-25-backend-design-audit/README.md).

## Problem

Six stores held facts about one direct call and were joined by generation numbers. While the
caller's connection was replaced, the open prompt was parked in one store and the call in another.
Nobody read the answer to a parked prompt. A held call and its acceptance could change one after
the other, so a call could resume without the user's consent.

A caller that hung up at that moment recorded a withdrawal for the replacement to send. The
replacement looked for one only when it started, so a hang-up just after that was never sent.

## Solution

The call slot holds the call in one of five phases, each with only its own data.

| Phase | Data |
| --- | --- |
| Dialing | The user's own offer and its deadline |
| Ringing | The peer's offer, the open prompt and who waits for the answer |
| Accepted | The acceptance and the session that answers with it |
| Active | The session whose controller runs the call, and whether the user hung up |
| Held | The acceptance, the end the user hears if the caller never returns, and its timer |

- Every step names the call by its `CallId` and happens under the slot's lock.
- The answer to a prompt goes out under that lock. Whether a negotiation received it decides who
  has the call. If none did, the call is held for the caller's next session.
- A `Withdraw` is recorded and applied in one step, so a session that claims the offer finds both or
  neither.
- `WithdrawnOffers` wakes the peer's session. No session learns whether the peer read what it sent
  before its connection failed, so every session sends each withdrawal once, always before a newer
  offer, until the peer's prompt has expired. A replacement that cannot place the call again
  withdraws it too.
- That holds across a restart of the manager, which follows a change of the network settings. The
  next iteration takes the undelivered hang-ups over, unless it runs as another identity: that would
  tell the peer who else the user is. Deleting the contact forgets them, also between two iterations.
- A connection that waits behind the current session applies every `Withdraw` as soon as it reads
  it. A replacement sends its withdrawals first, so one often arrives before the offer it names.
- When two calls cross, `CallSlot::activate` decides whether the peer still wants its own. It checks
  for a withdrawal in the step that starts the call. A withdrawn offer starts nothing, and the
  user's own call goes on with its own offer. An offer that the app no longer remembers counts as
  withdrawn, because its withdrawal would be forgotten too.
- A withdrawal also ends a call that already runs, whichever connection it arrives on. The old
  connection can look alive for a while after the caller has left it.

## Pitfalls

- Something handed to a session through a channel can go unread. `PendingAnswer` and `CarriedCall`
  give the call up when they are dropped, so it is held and not left without an owner.
- An active or held call takes no microphone that opens late. Only the browser runs that code, so
  every change to `rust/telepathy-core/src/engine/call/slot/` needs the browser suite. The `too_late` tests cover both cases.
- An offer that is over is discarded without a negotiation. Treating it as one would end the
  session of a room member who is not a contact.

- An older app that is dialing ends its own call on any `Withdraw`. Send none for an offer the peer
  never got, and none after its prompt has expired. A user of such an app who calls back within ten
  seconds of a hang-up, while the connection is replaced or the manager restarts, can lose that call.
- A plain goodbye names no offer and can belong to an earlier call. It closes the prompt, and the
  caller may still send the offer again.

## Tests

`rust/telepathy-core/src/engine/call/slot/tests/` covers the phases. The `sess_01_*` tests and
`offer_protocol_hang_up_while_the_replacement_takes_over_is_always_withdrawn` replace real sessions.
`every_new_session_withdraws_an_offer_the_peer_may_still_ring_for` lets one connection after the
other fail, and `a_crossing_offer_withdrawn_before_the_held_answer_leaves_the_users_call` withdraws
in the last moment before the answer. `a_restarted_manager_repeats_the_hang_up` and
`quitting_right_after_a_hang_up_still_tells_the_peer` stop the manager. The `hang_up` system tests do
the same to real clients, where the network decides what arrives first.
