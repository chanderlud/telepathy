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
  - rust/telepathy-core/src/engine/session/negotiation/outgoing/
  - rust/telepathy-core/src/engine/call/controller/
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
with `Goodbye(AudioDeviceError)` alone, as v2.11.0 does too. So a goodbye with a reason cannot be
dropped like the plain one. `offer_call` holds it for `GOODBYE_GRACE`, the half second a room
offer already waits after a goodbye. An answer to the offer in that time is handled as usual. At
the end of the wait the goodbye counts as the answer and ends the call with its reason.

The goodbye can still be the old one at that point, with the callee's user about to answer. So the
caller also sends `Withdraw` for the offer and marks it void, as for every offer it gives up by
itself. A callee that still rings closes its prompt, and one that answers late gets a goodbye. A
callee that had answered with the goodbye records the withdrawal and does nothing else, which was
checked against the code of v2.11.0.

A goodbye that arrives while one is held replaces it and keeps the first deadline. Read as an
answer at once, it would end the offer without the `Withdraw`, and a peer could also keep the
offer waiting by repeating it.

## Pitfalls

- A stale goodbye and an answer look the same on the wire. Only an answer that follows tells
  them apart, so the call survives only when the peer answers within the half second. When its
  user takes longer, the caller gives the call up with the old reason and withdraws the offer.
  Keeping that call needs a goodbye that names its call, which changes the wire format.
- An answer that becomes readable in the instant the wait ends can lose to it, because one
  `select!` takes both without an order. The caller then withdraws the offer and ends the
  callee's call with a goodbye, so both sides end cleanly.
- Goodbyes for a stopped or a replaced session have a wait of their own in
  `handle_outgoing_hello_response`, and the hold leaves them to it.

## Test coverage

With a scripted peer, in `call/offer_protocol/goodbye_grace.rs`:

- `ms_calls_22_an_error_goodbye_that_crosses_ours_leaves_the_next_call_ringing`
- `ms_calls_22_a_device_goodbye_that_crosses_ours_leaves_the_next_call_ringing`
- `ms_calls_22_an_error_goodbye_that_answers_the_next_call_ends_it_with_its_reason`
- `ms_calls_22_a_device_goodbye_that_answers_the_next_call_ends_it_with_its_reason`
- `ms_calls_22_a_caller_that_gives_up_after_a_held_goodbye_tells_the_callee`
- `ms_calls_22_two_goodbyes_ahead_of_the_answer_leave_the_next_call_ringing`
- `ms_calls_22_two_goodbyes_and_no_answer_end_the_next_call_with_the_later_reason`
- `ms_calls_22_more_goodbyes_do_not_extend_the_wait_of_the_first`
- `ms_calls_13_a_goodbye_that_crosses_the_error_goodbye_leaves_the_next_call_ringing`, for the
  goodbye without a reason

With a scripted caller, in `call/scripted_call/device_failures.rs`:

- `ms_calls_22_a_prompt_closes_when_the_caller_gives_up_after_the_apps_goodbye`
- `ms_calls_22_a_withdrawal_after_the_callees_goodbye_changes_nothing`
