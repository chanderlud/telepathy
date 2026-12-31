---
title: An Offer's Deadline Restarted With Every Session That Handled It
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: telepathy-core session and call lifecycle
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "The callee is prompted for a call the caller gave up on tens of seconds earlier, after a reconnect"
  - "Accepting that prompt opens a one-sided call: the caller logs session_message_unexpected HelloAck"
  - "A prompt transferred to a replacement session, or parked for one, stays open up to ten seconds longer than the offer"
  - "A caller whose offer is re-driven on a collision replacement rings for its whole window again"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - accept-prompt
  - session-collision
  - deferred-candidate
tags: [offer-deadline, hello-timeout, deferred-candidate, prompt-transfer, re-drive, session-protocol]
---

# An Offer's Deadline Restarted With Every Session That Handled It

> **Update, 2026-12-26.** The call slot now holds the prompt, the acceptance, the held call and the
> user's own offer. The types named here are gone and the rules still hold. See
> [answer-lost-while-the-caller-reconnects](answer-lost-while-the-caller-reconnects-2026-12-26.md).

Finding: [session-1](../../findings/2026-12-18-network-race-audit/session.md#session-1-a-promoted-deferred-candidate-prompts-for-an-offer-the-caller-abandoned-while-it-was-parked).

## Problem

An offer (one `Hello` and its `offer_id`) can pass through several sessions: a
collision replaces the session it arrived on, the callee's prompt parks for the
replacement and is adopted when the caller re-drives the same offer, or the `Hello`
reaches a reconnection parked as a deferred candidate and waits there until the
predecessor ends. Each of those places started its own timer from scratch:

- the caller's `hello_deadline` was `now + window` on every call to
  `negotiate_outgoing_call`, so a re-drive restarted it;
- the callee's prompt slept a fresh `HELLO_TIMEOUT` in every negotiation, so an
  adopted prompt restarted it;
- the parked-prompt reaper slept `HELLO_TIMEOUT` from the moment it parked;
- a `Hello` buffered on a deferred candidate had no deadline at all, and was
  negotiated as fresh on promotion, however old it was.

## Fix

Each side keeps one deadline per offer and every path reuses it.

- The callee records each peer's offers in `IncomingOffers` (in
  `rust/telepathy-core/src/engine/directory/offers/`): the first receipt of an `offer_id`, on any session of the
  peer, fixes its deadline at `HELLO_TIMEOUT`. The deferred candidate records the
  buffered `Hello` when it reads it. The idle loop looks the offer up for every
  `Hello`; an offer past its deadline (unless the user accepted it and it can still be
  re-driven) is discarded with `Reject { reason: Unanswered }`
  (`incoming_offer_expired_discarded`) before any prompt or slot.
- The prompt sleeps until that deadline (`sleep_until`), and so does the parked
  prompt's reaper, which now carries the offer (`PromptOffer`). Adoption also requires
  the re-driven `Hello` to name the parked prompt's offer.
- The caller stores its deadline with the pending offer (`OutgoingOffers::deadline_for`),
  set at the first `Hello` write and reused when the same offer is re-driven.
- The caller's window is strictly longer than the callee's (`HELLO_TIMEOUT` plus
  `OFFER_ANSWER_MARGIN`, plus the ringtone extension), so expiry is decided by the
  callee, which tells the caller (see
  [offer-scoped answers](offer-answers-not-scoped-to-their-offer-2026-12-18.md)).

Deadlines stay local to each side, so the clocks never need to agree.

## Tests

In `rust/telepathy-core/tests/core_integration_test/call/offer_protocol/`, against a
scripted peer (`scripted_peer.rs`):

- `offer_protocol_redriven_offer_keeps_the_callers_first_deadline` (ended at 15.0 s
  before the fix, 12 s after);
- `offer_protocol_transferred_prompt_keeps_the_callees_first_deadline` and
  `offer_protocol_parked_prompt_expires_at_the_offers_first_deadline` (both closed at
  14.0 s before the fix, 10 s after);
- the audit's `race_audit_session_promoted_candidate_prompts_for_offer_abandoned_while_parked`,
  in the same file.

## Prevention

A timeout that belongs to a protocol object (an offer, a request) is a property of
that object: store its deadline with it the first time it is seen and read it back
everywhere else. A `sleep(TIMEOUT)` in a function that can run more than once for the
same object restarts the clock each time.
