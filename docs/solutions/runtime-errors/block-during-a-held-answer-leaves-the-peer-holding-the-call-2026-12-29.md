---
title: A Block During a Held Answer Left the Peer Holding the Call
date: 2026-12-29
category: docs/solutions/runtime-errors/
module: telepathy-core session negotiation
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A contact that is blocked or removed right after it answered a call keeps showing that call for up to ten seconds and then reads 'The session was stopped'"
  - "The contact answers other callers with Busy during that time"
  - "A call placed right after a hang-up on a held answer ends with '… did not accept the call'"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/session/idle.rs
  - rust/telepathy-core/src/internal/session/negotiation/outgoing.rs
  - rust/telepathy-core/src/internal/session/negotiation/incoming.rs
  - rust/telepathy-core/src/internal/call/controller/mod.rs
tags: [block-list, contact-removal, goodbye, session-stopped, held-call, hang-up, crossing-goodbye, scripted-peer, mutation-campaign]
---

# A Block During a Held Answer Left the Peer Holding the Call

Finding: MS-CALLS-24 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/calls.md).

## Problem

A session that stops in the middle of a negotiation tells its peer `Goodbye(SessionStopped)`. A
peer that has answered reads that as a session it can get back. It keeps the call without audio
until ten seconds after its user accepted, answers other callers with `Busy` and then shows "The
session was stopped". That is right when a dial of the app's own replaces the session, because
the app sends its offer again on the new one.

Blocking a peer and removing a contact stop the session too, and both end the call first. The
negotiation looked only at the session. In three places it wrote `Goodbye(SessionStopped)` for a
call that no session would offer again.

- The caller holds the callee's answer for its own dial (`handle_outgoing_hello_response`).
- The callee holds its own answer for its own dial (`answer_accepted_offer`).
- The answer is read after the call has ended (`call_handshake`), which happens when the block
  and the answer cross.

A fourth place said nothing. A caller whose session stopped while its offer waited withdrew the
offer only when the hang-up won the `select!` over the stop.

v2.11.0 and this code react alike. The peer that had answered held the call for 10.0 seconds
after its accept in both. After `Goodbye(None)`, the goodbye of a hang-up, it was idle within
11 ms.

## Solution

`SessionIo::leaves_call_to_another_session` answers the question all three places ask. It is true
when the session has stopped or was replaced and the call still holds the call slot. Only then
does the peer hear `SessionStopped` or `SessionReplaced`. A call that is over takes the path of
a hang-up. The caller says `Goodbye(None)` to a callee that answered, and the callee answers a
caller that waits with `Reject(Declined)`.

`offer_call` leaves its wait through `leave_offer`, whether the session stopped or the user
hung up. An offer whose call is over is withdrawn in both cases, and a session that the app's own
dial replaced still says so.

The caller's held answer no longer writes a goodbye of its own after a hang-up. It goes on to
`call_handshake`, which finds the call over, says goodbye and expects the peer's goodbye to
cross it. The removed branch did not expect that goodbye, so a peer that hung up in the same
moment ended the user's next call with it.

`block_peer` is unchanged. It refuses the peer in the runtime, hangs up, removes the session and
returns, within a millisecond in every run. The session's writer task sends the goodbye. A peer
that reads nothing keeps its connection for `FINISH_TIMEOUT`, one second, as before.

## Pitfalls

- The call slot is free as soon as the user hangs up on a call that nobody answered, before the
  negotiation has written anything. A block that waits for the slot before it disconnects still
  reads `Goodbye(SessionStopped)`. The review that found this tried it.
- The helper looks at the session first and at the call second. A block and a removed contact
  end the call before they stop the session, so a negotiation that sees the stop also sees the
  end of the call. Read the other way round, the call can end between the two looks. No test can
  hold a block there.
- A shutdown and a manager restart stop the sessions and end the user's unanswered call in one
  directory turn, the sessions first. A negotiation that is polled inside that turn finds a
  stopped session with a live call and answers as it did before the fix. That did not happen in
  200 shutdowns after the fix, where the peer read a hang-up or a withdrawal every time. Before
  it, a peer that had answered read `SessionStopped` 100 times of 100, and a peer that still
  rang read nothing 59 times of 100.
- A block while the peer's prompt is parked for a replacement session, or while an accepted call
  waits for the caller's next session, says nothing. No session of the peer has the call then,
  and the peer learns of the end from its closed connection.

## Test coverage

With a scripted peer, in `call/offer_protocol.rs`:

- `ms_calls_24_blocking_a_peer_whose_answer_is_held_hangs_up_on_it`
- `ms_calls_24_removing_a_contact_whose_answer_is_held_hangs_up_on_it`
- `ms_calls_24_blocking_a_caller_whose_answer_is_held_declines_its_offer`
- `ms_calls_24_a_block_that_crosses_the_peers_answer_ends_the_peers_call`, which blocks 24
  contacts between 0 and 920 µs after their answers
- `ms_calls_24_an_offer_on_a_session_the_callees_dial_replaced_is_not_withdrawn`, for a call that
  goes on
- `ms_calls_24_a_goodbye_that_crosses_the_hang_up_on_a_held_answer_leaves_the_next_call`

With two apps, in `blocking.rs`:

- `ms_calls_24_blocking_a_callee_whose_answer_is_held_ends_its_call_at_once`
