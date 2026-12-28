---
title: A Goodbye With a Reason for the Previous Call Ended the Next One
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core session negotiation
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "A call placed right after both sides ended the last one ends with '… did not accept the call because of an unexpected problem'"
  - "The callee accepts and the caller's app is idle"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/session/negotiation/outgoing.rs
  - rust/telepathy-core/src/internal/call/controller/mod.rs
tags: [goodbye, crossing-goodbye, goodbye-grace, redial, scripted-peer, mutation-campaign]
---

# A Goodbye With a Reason for the Previous Call Ended the Next One

Finding: MS-CALLS-22 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/calls.md).

## Problem

A side that ends a call with a goodbye marks its session, because the peer's goodbye for the same
call may still be on its way (`expect_crossing_goodbye`). The wait for the next offer's answer
dropped that goodbye only when it had no reason. When the peer had ended the call with a reason,
for a message it could not read or a failed device, and the user called again at once, the old
goodbye was read as the answer to the new offer. The call ended, and the `HelloAck` that followed
was ignored.

## Solution

`Goodbye` names no call, and a callee whose setup fails after its user accepted answers an offer
with `Goodbye(AudioDeviceError)` alone, as v2.9.1 does too. So a goodbye with a reason cannot be
dropped like the plain one. `offer_call` holds it for `GOODBYE_GRACE`, the half second a room
offer already waits after a goodbye. An answer to the offer in that time is handled as usual. At
the end of the wait the goodbye counts as the answer and ends the call with its reason.

## Pitfalls

- A stale goodbye and an answer look the same on the wire. Only an answer that follows tells
  them apart, so the fix helps a peer that answers within the half second. A user who takes
  longer to answer still finds that the caller gave up. A goodbye that names its call would close
  this, and it changes the wire format.
- Goodbyes for a stopped or a replaced session have a wait of their own in
  `handle_outgoing_hello_response`, and the hold leaves them to it.

## Test coverage

With a scripted peer, in `call/offer_protocol.rs`:

- `ms_calls_22_an_error_goodbye_that_crosses_ours_leaves_the_next_call_ringing`
- `ms_calls_22_a_device_goodbye_that_crosses_ours_leaves_the_next_call_ringing`
- `ms_calls_22_an_error_goodbye_that_answers_the_next_call_ends_it_with_its_reason`
- `ms_calls_22_a_device_goodbye_that_answers_the_next_call_ends_it_with_its_reason`
- `ms_calls_13_a_goodbye_that_crosses_the_error_goodbye_leaves_the_next_call_ringing`, for the
  goodbye without a reason
