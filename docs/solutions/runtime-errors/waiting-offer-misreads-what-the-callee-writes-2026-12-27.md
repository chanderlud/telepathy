---
title: A Waiting Offer Ended, Stayed Open or Left the Callee Behind Because of What the Callee Wrote
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-core session negotiation
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A call placed right after a hang-up ends with 'Received an unexpected message from …'"
  - "An outgoing call keeps ringing past its deadline while the callee keeps sending"
  - "The callee stays in a call, or keeps ringing, after the caller gave the call up"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/session/negotiation/outgoing.rs
  - rust/telepathy-core/src/internal/call/controller/mod.rs
tags: [offer, hello, withdraw, deadline, chat, scripted-peer, mutation-campaign]
---

# A Waiting Offer Ended, Stayed Open or Left the Callee Behind Because of What the Callee Wrote

Findings: MS-CALLS-01, MS-CALLS-02 and MS-CALLS-04 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/calls.md).

## Problem

A caller that has sent its `Hello` reads the control stream until the offer is answered or over.
Three things the callee can write were handled wrongly.

- Chat and video controls. A callee writes them until it reads the caller's goodbye. A caller that
  hung up and called again read them during the new offer, took them for an answer it did not
  expect and ended the call. It sent no `Withdraw`, so the callee rang for a call nobody was in.
- Anything, without a pause. The deadline wrapped the read in `timeout`, which polls the read
  first. While a message was always ready, the deadline was never looked at.
- An answer the caller cannot use, or bytes it cannot decode. The caller ended its call and sent
  `Reject` with its own offer id, or nothing. A callee in a call ignores a `Reject`, and a callee
  whose prompt was still open kept ringing. Its user could accept, and then sat in a call alone.

## Solution

All in `offer_call` and `handle_outgoing_hello_response`.

- `Chat` and `Video` are skipped like `KeepAlive`. They belong to the call that ended.
- The deadline is a `select!` branch of its own. The branches are polled in random order, so it
  is reached within a few messages however fast the callee writes.
- The caller sends `Withdraw` for its offer when it refuses a `HelloAck` and when it ends on a
  message it cannot read. A prompt closes on it, and the controller of a call that already started
  ends on it as it does when the caller hangs up during the answer.

## Pitfalls

- Every way a caller ends an offer by itself has to reach the callee as a `Withdraw` or a goodbye.
  A `Reject` names an offer of the peer, so it means nothing to the peer that received the offer.
- Do not wrap a read in `timeout` when the peer decides how often the read is ready.

## Test coverage

In `call/offer_protocol.rs`, with a scripted callee:

- `ms_calls_01_messages_of_the_previous_call_leave_the_next_offer_waiting`
- `ms_calls_02_an_offer_expires_while_the_callee_keeps_writing`
- `ms_calls_04_a_caller_that_refuses_an_answer_withdraws_its_offer`
- `ms_calls_04_a_caller_that_cannot_read_the_callee_withdraws_its_offer`
