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
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/directory/continuity.rs
  - rust/telepathy-core/src/internal/directory/state.rs
  - rust/telepathy-core/src/internal/session/idle.rs
  - rust/telepathy-core/src/internal/session/negotiation/incoming.rs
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

The acceptance is a state of the offer's record in `IncomingOffers`, which is `Open`, `Accepted` or
`Withdrawn`. Whatever supersedes or forgets the offer forgets the acceptance with it.

- `retire_acceptance` returns the offer to `Open` when its call or negotiation ends. Only a session
  lost under the call leaves the acceptance standing. The offer keeps its first deadline.
- `carry_acceptance` hands it to a different session from the one that last used it, for ten seconds
  from the user's answer. Carrying it over does not extend that time.
- `reserve_incoming` claims the call slot and carries the acceptance in one directory turn.

## Pitfalls

- Retiring the acceptance when the call becomes active breaks real calls. A caller can re-drive an
  offer whose call is already active on a session that is being replaced.
- Keeping it only while the session is marked as replaced also breaks them, because the caller's
  goodbye can arrive before the replacement is admitted.
- Protecting withdrawn records from eviction would let a peer grow the record without a limit.

## Tests

`call/accepted_offers.rs` replays offers from a scripted caller, because the app never repeats an
offer id. The state transitions have unit tests in `directory/continuity.rs`. No test covers a replay
after call setup failed.

## Related

- [An accepted call is held while it moves to a new session](accepted-call-ends-during-collision-2026-12-22.md)
- [Glare Replacement Loses the Call Offer](glare-replacement-loses-call-offer-2026-11-29.md)
