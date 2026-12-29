---
title: A Peer That Was Killed and Started Again Waited Behind Its Dead Session
date: 2026-12-29
category: docs/solutions/runtime-errors/
module: telepathy-core session bootstrap
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A call placed right after the app was force-stopped and opened again ends with '… did not respond to the call', and the contact never sees it"
  - "The contact logs session_collision_deferred_candidate and session_candidate_message_buffered, and about half a minute later TransportRecv on the old session"
  - "The contact keeps showing a call with an app that was killed for half a minute"
root_cause: missing_workflow_step
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/session/peer_silence.rs
  - rust/telepathy-core/src/internal/session/mod.rs
  - rust/telepathy-core/src/internal/session/bootstrap.rs
tags: [session-collision, deferred-candidate, force-stop, restart, keep-alive, liveness, android, mutation-campaign]
---

# A Peer That Was Killed and Started Again Waited Behind Its Dead Session

Finding: MS-CALLS-25 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/calls.md).

## Problem

A connection that arrives while a session of the same peer exists is parked behind that session,
unless the tie-break of a collision prefers it (the side with the lower key keeps the connection
it dialed). A process that is killed closes nothing. When it starts again and dials, a contact with
the lower key parked the new connection behind the session of the dead process, until the transport
gave that one up about half a minute later. A call offer in that time was buffered, never shown
and withdrawn by its caller after twelve seconds.

## Solution

A peer dials only while it has no session. So a newer connection behind a connection that stays
silent comes from a peer that has lost the older one.

- A connection that is parked challenges the session ahead of it.
- The session's connection monitor watches the count of received datagrams. The transport of each
  side pings after five seconds without one, so a peer that is there is heard at least that often.
  When the peer has been silent for eight seconds, counted from its last datagram, and the newer
  connection still waits, the monitor closes the connection. The session ends as on a connection
  that timed out, and the parked connection takes its place with the offer it buffered.
- A datagram after the challenge answers it for good. Two dials that crossed leave a connection
  parked for the whole session, and a gap in the network must not move that session later.

## Pitfalls

- iroh 1.6 offers no ping for a connection, and a `KeepAlive` on the control stream is out of
  protocol while a prompt is open. The count of received datagrams in `Connection::stats` is the
  one sign of life that needs nothing from the peer's app.
- Close the connection and leave the session alone. Stopping the session tells the user "The
  session was stopped" for a call on it, where a lost connection says "The call ended
  unexpectedly".
- Only a session that a newer connection waits behind may be closed for silence. Without one the
  transport's own timeout decides, which bears gaps of up to half a minute.
- A process that is killed can be played in a test by a client on a runtime with one worker thread
  that the test blocks. Dropping the client or its runtime would close its connections.

## Test coverage

In `session/restarted_peer.rs` of the core integration suite:

- `a_peer_that_was_killed_and_started_again_can_call_a_contact_that_sorts_first`
- `a_peer_that_was_killed_and_started_again_can_call_a_contact_that_sorts_last`
- `a_call_with_a_peer_that_was_killed_ends_when_the_peer_is_back`
- `a_session_whose_peer_answers_late_keeps_its_place_before_a_newer_connection`
- `a_session_heard_beside_a_newer_connection_survives_a_later_silence`
- `a_silent_session_keeps_its_place_once_the_newer_connection_is_gone`

The unit tests of `PeerSilence` in `session/peer_silence.rs` pin the limit and what answers a
challenge.
