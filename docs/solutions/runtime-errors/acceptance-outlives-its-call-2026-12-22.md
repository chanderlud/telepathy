---
title: A Call the User Accepted Once Could Be Started Again Without a Prompt
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-core call offers
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "A contact repeats an offer after the call ended and gets a call without a prompt"
  - "The microphone is open while the app shows no call"
  - "A withdrawn offer is answered after four later withdrawals"
  - "A contact's offer is answered after the user hung up on their own call to that contact"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/call/slot/
  - rust/telepathy-core/src/engine/directory/calls.rs
  - rust/telepathy-core/src/engine/session/negotiation/incoming/
tags: [call-offer, consent, replay, accept-prompt, session-collision]
---

# A Call the User Accepted Once Could Be Started Again Without a Prompt

Findings: [SEC-001](../../findings/2026-12-19-security-audit/SEC-001-replaying-an-accepted-offer-id-after-the-call-en.md),
[SEC-013](../../findings/2026-12-19-security-audit/SEC-013-accepted-offer-ids-can-authorize-later-calls-wit.md),
[SEC-043](../../findings/2026-12-19-security-audit/SEC-043-offer-registry-eviction-lets-a-replayed-hello-re.md).

## Problem

After a dial collision the caller sends its offer again on the replacement session, and the callee
answers it with the acceptance the user already gave. That acceptance was kept in a registry of its
own, apart from the record of the offer. It outlived the call, was renewed each time it was applied,
and survived both a withdrawal and the eviction of the withdrawn offer. Sending the same `offer_id`
again within ten seconds started a call without asking.

## Solution

The call slot holds the acceptance next to the call it was given for, under that call's generation.
Once another call owns the slot, or none does, it answers nothing. No exit has to revoke it.

- `CallSlot::carry_acceptance` hands it to a different session from the one that last used it, for ten
  seconds from the user's answer. Carrying it over does not extend that time, and a hang-up ends it.
- A withdrawal or the removal of the contact keeps every other session from using it.
- Calling a peer accepts an offer of that peer that crosses the call. That acceptance is bound to the
  user's own call in the same way.
- `reserve_incoming` claims the call slot and carries the acceptance in one directory turn.

## Pitfalls

- Retiring the acceptance when the call becomes active breaks real calls. A caller can re-drive an
  offer whose call is already active on a session that is being replaced.
- Keeping it only while the session is marked as replaced also breaks them, because the caller's
  goodbye can arrive before the replacement is admitted.
- Protecting withdrawn records from eviction would let a peer grow the record without a limit.
- The acceptance was first kept in the offer's record and revoked on each exit. The exit for an offer
  that crossed the user's own call was missing, so that acceptance outlived a hang-up.

## Tests

`call/scripted_call/` replays offers from a scripted caller, because the app never repeats an
offer id, also after the call's setup failed. The rules have unit tests in `rust/telepathy-core/src/engine/call/slot/`, and
`the_answer_to_a_crossed_offer_ends_with_the_users_own_call` in `rust/telepathy-core/src/engine/directory/calls.rs` covers the crossing.

## Related

- [An accepted call is held while it moves to a new session](accepted-call-ends-during-collision-2026-12-22.md)
- [Glare Replacement Loses the Call Offer](glare-replacement-loses-call-offer-2026-11-29.md)
