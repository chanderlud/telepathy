---
title: A Call or a Prompt Ended on a Message Nobody Expected and the Peer Was Not Told
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core call controller and session negotiation
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "One side shows 'The call ended unexpectedly' while the other stays in the call and hears nothing"
  - "An outgoing call keeps ringing for twelve seconds although the callee's prompt has closed"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/call/controller/
  - rust/telepathy-core/src/engine/session/negotiation/incoming/
tags: [goodbye, reject, decode-error, version-skew, scripted-peer, mutation-campaign]
---

# A Call or a Prompt Ended on a Message Nobody Expected and the Peer Was Not Told

Findings: MS-CALLS-13 and MS-CALLS-14 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/calls.md).

## Problem

A control message that does not decode is not a session error. The session goes on, and only
what was running on it ends. Two places ended their side and sent nothing.

- The controller of a running call. `call_controller` returns the read error, and
  `run_direct_call` turns it into an ending with "The call ended unexpectedly". The error goodbye
  in `call_handshake` is only sent for an `Err`, and this ending is an `Ok`. The peer stayed in
  the call, with no audio, until its user hung up.
- The wait for the user's answer. `await_answer` closes the prompt on a message it cannot read
  and on one that is out of protocol during an offer. The caller kept ringing until its own
  deadline and then showed "did not respond".

Both need a peer that sends what this build does not know, which a peer of a later build can do
on the same ALPN.

## Solution

- `run_direct_call` sends `Goodbye` with the error's reason for every controller error that
  leaves the session up, and records that a goodbye of the peer may cross it.
- `await_answer` answers the offer with `Reject(Declined)` when it closes the prompt by itself.
  It sends nothing after a goodbye or a withdrawal, when the caller moved on to another offer,
  and when the session is gone.

## Pitfalls

- An ending that is built from an error is not an error for the code that sends the error
  goodbye. Whoever ends a call or an offer by itself has to say so on the stream, see also
  [the waiting offer](waiting-offer-misreads-what-the-callee-writes-2026-12-27.md).
- A goodbye sent by this side has to be followed by `expect_crossing_goodbye`, or the peer's own
  goodbye for the same call ends the next offer.

## Test coverage

With a scripted peer:

- `ms_calls_13_a_call_that_ends_on_an_unreadable_message_says_goodbye` in `call/offer_protocol/unreadable_messages.rs`
- `ms_calls_13_a_goodbye_that_crosses_the_error_goodbye_leaves_the_next_call_ringing` in the same
  file, for the second pitfall
- `ms_calls_14_a_prompt_that_closes_on_an_unreadable_message_answers_its_offer` in
  `call/scripted_call/`
