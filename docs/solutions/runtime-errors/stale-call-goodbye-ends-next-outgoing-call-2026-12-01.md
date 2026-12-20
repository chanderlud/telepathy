---
title: The Peer's Crossing Hang-Up Goodbye Ends the Next Outgoing Call
date: 2026-12-01
category: docs/solutions/runtime-errors/
module: telepathy-core session and call lifecycle
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "After both sides hang up together, the caller's immediate redial ends with '<peer> did not accept the call'"
  - "The callee shows Connected on that redial and stays on the call screen; nobody else is in the call"
  - "Caller logs session_message_unexpected HelloAck; callee logs call_controller_unexpected_message KeepAlive every 10 s"
  - "System test test_call_double_hang_up_then_next_call_connects fails intermittently (about 1 in 10 full passes)"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - call-controller
  - call-slot
  - session-manager
tags: [goodbye, double-hang-up, stale-message, call-negotiation, split-brain, concurrency]
---

# The Peer's Crossing Hang-Up Goodbye Ends the Next Outgoing Call

Finding: [call_negotiation-5](../../findings/2026-12-01-core-race-hunt/call_negotiation.md#call_negotiation-5-the-peers-crossing-hang-up-goodbye-ends-the-next-outgoing-call-on-one-side-only).

## Problem

When both peers hang up a direct call at the same moment, each `call_controller` takes
its `end_call` branch and writes `Goodbye { reason: None }`. The two goodbyes cross, and
neither controller reads the other's. Each one lands on the peer's session after the call
is over.

On the callee that is harmless. The caller's goodbye was written before its next `Hello`,
so the callee's idle session reads it first and drops it as `session_message_unexpected`.
On the caller nothing orders the peer's goodbye against the redial. If the caller dials
again before reading it, `negotiate_outgoing_call` sees it while waiting for `HelloAck`,
and `handle_outgoing_hello_response` ends the new call with "did not accept". The callee
never refused that offer: it auto-accepts, sends `HelloAck` and connects. The caller's
idle session drops that `HelloAck`, so the callee's controller waits on a call nobody
else is in.

## Constraints

`Goodbye` carries no call identity. `Hello.offer_id` identifies offers, but neither
goodbyes nor answers echo it. Making a goodbye name its call would mean a new field on
`Goodbye` (or on `HelloAck`) under the same ALPN, plus a fallback for peers that do not
send it. In the meantime, the existing meanings of a plain goodbye during negotiation have
to keep working:

- a glare peer withdrawing its own offer (`end_call` while it waits for our `HelloAck`,
  or `hello_ack_held_for_winning_dial` hung up),
- the withdrawn-offer goodbye `session_outer` sends first on a new session,
- room teardown goodbyes, which have their own grace window
  ([room rejoin grace](room-rejoin-stale-goodbye-grace-2026-08-05.md)).

## Solution

Local knowledge is enough, because a stream preserves order.

- `call_controller` calls `SessionState::expect_crossing_goodbye()` whenever it ends the
  call by writing its own goodbye: the hang-up branch, the stream-error branch, and teardown
  during `Connected` delivery. When the controller ends because it *read* the peer's
  goodbye, nothing is recorded.
- `SessionState::observe_peer_message` runs on every message the session reads outside
  a call, both in `session_inner` and in the `negotiate_outgoing_call` loop. The peer wrote
  its crossing goodbye inside the previous call, so the goodbye reaches us before anything
  the peer sends after that call: keep-alives, a `Hello`, or an answer to our next `Hello`.
  A goodbye consumes the record and reports it as the crossing one. Any other message
  clears the record, because it proves no crossing goodbye is still in flight. Chat and
  video can come from the previous call, so they leave the record alone.
- In a direct outgoing negotiation, a `Goodbye { reason: None }` that consumes the record
  is logged as `stale_call_goodbye_ignored` and skipped. The negotiation keeps waiting for
  the real answer under its existing `HELLO_TIMEOUT` deadline.

## Why it is safe for glare and rooms

- **One goodbye at most.** The record is consumed by the first goodbye. A second goodbye,
  such as the peer hanging up on our new offer, takes the normal terminal path.
- **A glare withdrawal is never mistaken for the stale goodbye.** A peer that withdraws its
  own offer has already written its `Hello` on the same stream. Reading that `Hello`
  (in `session_inner`, or in the simultaneous-dial branch) clears the record before the
  withdrawal can arrive.
- **The withdrawn-offer goodbye is unaffected.** It starts a new session with a new
  `SessionState`, and that state has no record.
- **Only plain goodbyes are skipped.** A callee can answer our `Hello` with a goodbye only
  for an explicit reason: `AudioDeviceError` when `setup_call` fails, or
  `SessionStopped`/`SessionReplaced` when its session goes away during the prompt.
  Those still end the call or start the replacement wait, even while the record is set. A
  callee never answers a direct `Hello` with a plain goodbye, because a decline is `Reject`.
- **Rooms keep their own grace window.** In room negotiations the record is still consumed
  or cleared, but nothing is skipped. The room grace window handles room goodbyes as before.
- **Older peers are covered.** The check relies only on stream order and local state.

The one gap left is a crossing goodbye that carries a reason. If the peer's stream failed
at the moment we hung up, its goodbye has a reason, so it still ends our redial. That
needs a stream error and a hang-up to coincide on two machines, and closing it would need
the goodbye to identify its call.

## Rejected: answer an unexpected `HelloAck` with a goodbye

The split brain could also be broken from the other side: an idle session that reads a
`HelloAck` could send a goodbye so the peer's controller leaves the call. That goodbye
can itself become a stale message, though. If the peer's controller is already gone, for
example because the peer also hung up, the goodbye reaches the peer's idle session or its
next outgoing negotiation. There it is exactly the message this fix has to work around,
with nothing on the receiving side to mark it as stale. With the root cause fixed, the
unexpected `HelloAck` no longer comes from this race, so the defense was not added.

## Tests

- `race_call_negotiation_crossing_hang_up_goodbye_ends_next_call_on_one_side_only`
  (`call/negotiation_races.rs`) forces the ordering in-process. Bob is a scripted peer
  (`scripted_peer.rs`) that reads nothing while Alice hangs up and redials up to her
  second `outgoing_negotiation_waiting_hello_ack`. Bob then writes his goodbye for the
  first call into her negotiation, reads her goodbye and accepts her new offer. The test
  requires Alice to reach `Connected`, the ignore event to fire exactly once, and a
  later hang-up to reach Bob. Before the fix it failed 5/5 with
  `alice: CallEnded("… did not accept the call"), bob: Connected`. It used to park Bob's
  chat delivery to hold his controller; since 2026-12-18 a parked frontend callback
  no longer holds a controller, so the callee's side of this ordering is covered by the
  system test below.
- System test `test_call_double_hang_up_then_next_call_connects` passed 10/10 twice with
  the privileged runner and no reruns. In the run that kept all artifacts, one iteration
  logged `stale_call_goodbye_ignored` and still connected.

## Prevention

- When a terminal message carries no identity, look for an ordering guarantee before
  reaching for a wire change. A message written inside operation N precedes everything
  the same peer writes after N on that stream.
- Scope any "ignore this" record to exactly one message, and clear it on the first message
  that proves it is stale, so it cannot carry over into a later negotiation.
- Before adding a corrective message, check whether it can become the next stale message
  for some other negotiation.

## Related

- [A Hang-Up Permit Must Not Outlive the Call It Was Raised For](end-call-permit-outlives-its-call-2026-12-01.md): the local half of the same double hang-up.
- [Stale Room Teardown Goodbye Wedges the Rejoin Negotiation](room-rejoin-stale-goodbye-grace-2026-08-05.md): the room counterpart, solved with a grace window because in rooms a plain goodbye is also a legitimate answer to a `Hello` (a peer that has not rejoined abandons the handshake with one).
- [Hang-Up During a Glare Replacement Leaves the Callee's Prompt Parked](glare-hang-up-leaves-prompt-parked-2026-11-29.md): the withdrawn-offer goodbye this fix leaves alone.

