---
title: A Crashed Accept Prompt Must Release Its Pending Call Slot
date: 2026-12-01
category: docs/solutions/runtime-errors/
module: telepathy-core call slot lifecycle
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "After an incoming-call prompt task panics, every start_call/join_room fails with CallAlreadyActive until the session ends"
  - "Log shows session_error_recoverable with a JoinError while the call slot stays PendingIncoming"
  - "The caller waits the full HELLO_TIMEOUT instead of being rejected"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - accept-prompt
  - call-slot
tags: [accept-prompt, join-error, call-slot, pending-incoming, error-path]
---

# A Crashed Accept Prompt Must Release Its Pending Call Slot

Finding: [call_negotiation-3](../../findings/2026-12-01-core-race-hunt/call_negotiation.md#call_negotiation-3-a-crashed-accept-prompt-leaks-the-pendingincoming-slot).

## Problem

`negotiate_incoming_call` awaited the platform prompt's `JoinHandle<bool>` and used
`accept_result?`. When the prompt task panicked, the `JoinError` returned from the
negotiation with the `PendingIncoming` generation still held and nothing parked;
`PendingDirectCallSlot` has no `Drop`, and `session_outer`'s error path does not release
`PendingIncoming`. A `JoinError` is not session-critical, so the session kept running
with a slot nobody owned.

## Solution

Match on the prompt result. On `Err`: release the pending generation
(`release_pending`), close the prompt, send a best-effort `Reject` so the caller is
not left waiting, then return the error so the session still logs it.

## Update (prompts with an id)

The prompt is no longer a task whose `JoinHandle` the negotiation awaits. The
frontend shows it through the `IncomingCall` event and answers through
`answer_call(prompt_id, accept)`. A frontend that cannot show the prompt fails
that handler, and the delivery answers the prompt with a decline, so the offer
ends through the ordinary decline path and the pending slot is released at
once. A frontend that never answers is covered by the offer's deadline, which
closes the prompt first.

## Prevention

- Every exit from a negotiation that holds a pending slot must release or hand it off;
  avoid `?` while a `PendingDirectCallSlot` is held unless the error path is covered.
  Other `?` exits there are transport writes, which end the session.
- Regression test: `race_call_negotiation_crashed_accept_prompt_leaks_pending_incoming_slot`.
