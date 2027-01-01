---
title: An Open Prompt Dropped a Second Offer and Did Not See the Answer While the Caller Kept Writing
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-core session negotiation
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "The accept prompt closes, no new one opens, and the caller hears 'did not respond' twelve seconds later"
  - "The user accepts and the call stays on connecting while the caller keeps sending"
  - "A shutdown or restart waits seconds while a contact keeps sending during its own prompt"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/session/negotiation/incoming/
  - rust/telepathy-core/src/engine/session/control/reader.rs
tags: [offer, hello, accept-prompt, select, starvation, scripted-peer, mutation-campaign]
---

# An Open Prompt Dropped a Second Offer and Did Not See the Answer While the Caller Kept Writing

Findings: MS-CALLS-03 and MS-CALLS-05 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/calls.md).

## Problem

While the user is asked about an offer, `await_answer` waits for three things: the user's answer,
the stop of the session, and a message from the caller that interrupts the prompt.

- A `Hello` for another offer counted as out of protocol. The prompt closed and the `Hello` was
  dropped, so the second offer was never negotiated and its caller waited for its own deadline.
  The app withdraws an offer before it sends another one on the same session, so this needs a
  caller of another version or one whose negotiation failed. The call slot already treats the same
  input as another call when the prompt is parked.
- Withdrawals and answers that name another offer leave the prompt open. They were skipped in a
  loop inside the branch that reads the stream. A caller that wrote them frame after frame kept
  that branch ready, so the `select!` never came back to the user's answer or to the stop. An
  accepted call stayed unanswered, and a shutdown waited about four seconds in every run.

## Solution

- `await_answer` still closes the open prompt on a second `Hello`. It then gives the `Hello` back
  to the `ControlReader` with `put_back`, and the idle loop negotiates it as the next message. The
  prompt pause counts the closed prompt as one the caller gave up on.
- The `select!` is now inside the loop. It is `biased`, so the answer and the stop are polled
  before each message.

## Pitfalls

- A loop that reads the peer's stream inside one `select!` branch hides the other branches for as
  long as the peer keeps a message ready. Put the `select!` inside the loop.
- A scripted peer starves a reader more reliably when it flushes every small frame than when it
  writes large buffers, because flow control makes large writes arrive in bursts.

## Test coverage

In `call/scripted_call/prompts.rs`:

- `ms_calls_03_an_offer_that_follows_an_open_prompt_asks_the_user`
- `ms_calls_05_an_accept_is_answered_while_the_caller_keeps_writing`
- `ms_calls_05_a_shutdown_finishes_while_the_caller_keeps_writing`
