---
title: A Declined Contact Could Raise the Next Prompt at Once
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-core accept prompts
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "A contact that was just declined rings again as soon as the rejection reaches it"
  - "Offers sent and withdrawn at wire speed keep opening prompts"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/directory/offers/prompt_limit.rs
  - rust/telepathy-core/src/engine/directory/offers/
  - rust/telepathy-core/src/engine/session/negotiation/incoming/
  - rust/telepathy-core/src/engine/runtime/retry.rs
tags: [accept-prompt, call-offer, rate-limit, backoff]
---

# A Declined Contact Could Raise the Next Prompt at Once

Finding: [SEC-033](../../findings/2026-12-19-security-audit/SEC-033-a-declined-saved-contact-can-immediately-raise-a.md).

## Problem

Nothing limited how often one contact could open the accept prompt and play its ringtone.

## Solution

`PromptLimits` pauses a contact's prompts. During a pause, its offers get `Reject` with the reason
`Declined` and open no prompt.

- A declined or unanswered prompt pauses the contact for two seconds, doubling to a minute.
- Prompts that end another way, for example because the caller hung up, start to pause it with the
  third in a row. Hanging up and calling straight back is ordinary use, and so is a redial after a
  restart.
- An offer refused during a pause does not lengthen it.
- Accepting a call from the contact or calling it lifts the pause. A minute of quiet after the pause
  starts over.
- Room calls open no prompt and never reach the check.

The manager, room dials and prompts share `exponential_backoff_ms`.

## Tests

`a_declined_contact_cannot_raise_the_next_prompt_at_once` and
`offers_withdrawn_at_wire_speed_open_only_a_few_prompts` in `call/scripted_call/prompt_pause.rs`, and the unit
tests in `rust/telepathy-core/src/engine/directory/offers/prompt_limit.rs`. `a_paused_contact_can_still_join_the_room` covers room offers, which
the pause does not apply to.
