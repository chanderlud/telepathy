---
title: Two Users Ended Up in Different Calls When Their Offers Crossed
date: 2026-12-26
category: docs/solutions/runtime-errors/
module: telepathy-core session negotiation
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "One user is in a room and the other in a direct call, each shown as connected"
  - "Members of two different rooms appear in each other's room"
  - "One user hangs up while both call at once, and the other stays alone in a call"
  - "The user's own call ends with 'Received an unexpected message' after the peer withdrew a different offer"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/session/negotiation/crossing/mod.rs
  - rust/telepathy-core/src/engine/session/negotiation/outgoing/
  - rust/telepathy-core/src/engine/session/idle.rs
tags: [negotiation, offers, rooms, race, compatibility]
---

# Two Users Ended Up in Different Calls When Their Offers Crossed

Finding: SESS-03 of the [backend design audit](../../findings/2026-12-25-backend-design-audit/README.md).

## Problem

A session that waited for the answer to its own offer accepted any offer that crossed it. It
compared the public keys and never the kind of call or the room. The idle loop did compare them,
so the result depended on which message was read first.

A `Withdraw` read while dialing ended the user's own call, although it named the peer's offer.

## Solution

`rust/telepathy-core/src/engine/session/negotiation/crossing/mod.rs` holds the decision, without a transport, slot or clock.

- `refusal_for` compares the kind of call and the room hash. Both negotiation paths use it.
- Two offers for the same call are settled by the public keys, as before.
- Two offers for different calls both end. A direct caller hears that the contact is busy, and a
  room goes on without the contact.
- A `Withdraw` or an answer affects only the offer it names.
- `VoidOffers` remembers offers this side dropped or ended. The peer may still accept one and then
  runs a call this side is not in, so the acceptance is answered with a goodbye. This also applies
  while the next call to that peer rings.

## Pitfalls

- A replaced session must not answer Busy to a direct caller, because the caller's offer is
  re-driven on the replacement. The directory checks the session first.
- A room generation is local to its client. Only the room hash can be compared with the peer's.

## Different app versions

The wire format did not change. Two real builds ran 20 rounds of each of eight scenarios in both
key orders. New builds agreed with each other in every round. A new and an old build disagreed only
where the old app drops its own call without telling anyone, which only updating that app fixes.
