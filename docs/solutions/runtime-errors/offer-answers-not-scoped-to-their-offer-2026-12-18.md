---
title: Offer Answers Were Not Scoped to Their Offer, and Prompt Expiry Was Silent
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: telepathy-core session and call lifecycle
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "The callee's prompt disappears after ten seconds while the caller keeps ringing for another ten"
  - "A late Reject or Busy for an earlier call ends the caller's next call to the same peer"
  - "A late HelloAck for an earlier call starts the caller's next call before the callee answered it"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - call-negotiation
  - accept-prompt
  - session-protocol
tags: [offer-id, reject, busy, hello-ack, withdraw, prompt-expiry, session-protocol, alpn]
---

# Offer Answers Were Not Scoped to Their Offer, and Prompt Expiry Was Silent

Finding: [session-2](../../findings/2026-12-18-network-race-audit/session.md#session-2-the-caller-keeps-ringing-after-the-callees-accept-prompt-expired).

## Problem

In `telepathy/session/2` only the `Hello` named its offer. `HelloAck`, `Reject` and
`Busy` did not, so the caller took any of them as the answer to its live offer. A
caller that gave up wrote nothing, or a plain `Goodbye`, which the callee could only
apply to whatever prompt it held. And when the callee's prompt expired it told the
caller nothing: a caller that sent a ringtone, and so waited `HELLO_TIMEOUT + 10 s`, kept
ringing for ten seconds after the callee's prompt had closed.

## Fix

The session protocol moved to `telepathy/session/3` (`ALPN` in `internal.rs`), and
every message that answers or abandons an offer names it:

- `HelloAck { audio_header, offer_id }`, `Reject { offer_id, reason }`,
  `Busy { offer_id }`, and a new `Withdraw { offer_id }`. `RejectReason` is
  `Declined` or `Unanswered`, so the caller keeps its "did not accept" and "did not
  respond" copy apart.
- The caller ignores and logs an answer for any offer but its live one
  (`stale_offer_answer_ignored`), in negotiation and on an idle session.
- The caller sends `Withdraw` when it hangs up before an answer and when its own
  deadline passes. The withdrawn-offer record that a replacement session sends after a
  collision is now a list of withdrawn offer ids, and each is sent as a `Withdraw`.
- The callee closes the prompt for a matching `Withdraw` read during the prompt, on an
  idle session (a parked prompt), or behind a `Hello` buffered on a deferred
  candidate, and records the withdrawal so a later copy of that `Hello` is dropped. A
  withdrawal or answer for another offer leaves an open prompt alone.
- On prompt expiry the callee cancels the prompt, releases its exact pending
  generation, and only then writes a best-effort `Reject { reason: Unanswered }`, so
  the slot never waits on network I/O.

A `session/2` peer cannot connect to a `session/3` peer. The new side refuses its
handshake at once (`incoming_connection_failed`, TLS alert 120: no application protocol);
each dialer waits out its handshake timeout (about 30 s) and the new one then reports the
contact `Inactive` without retrying, because `open_session` treats `TimedOut` as final.
Ship the app and the CLI together.

## Tests

In `rust/telepathy-core/tests/core_integration_test/call/offer_protocol.rs`:

- `offer_protocol_late_answers_for_an_earlier_offer_leave_the_current_offer_ringing`
  (before the fix a stale `Reject` ended the live offer);
- `offer_protocol_caller_hang_up_withdraws_its_offer_by_id`,
  `offer_protocol_withdraw_closes_only_the_prompt_for_its_offer` and
  `offer_protocol_withdrawn_offer_buffered_on_a_candidate_never_prompts`;
- `offer_protocol_unanswered_prompt_ends_the_callers_offer_as_not_answered` (copy);
- `offer_protocol_session_2_peer_is_refused_in_both_directions`;
- the audit's `race_audit_session_caller_keeps_ringing_after_callee_prompt_expired`.

## Prevention

A message that answers a request must name the request. Without the id, a receiver
can only match "the latest", and every reordering (a late answer, a crossing
withdrawal, a re-drive on another connection) becomes a special case. Changing
`ProtocolMessage` is a protocol break: bump the ALPN.
